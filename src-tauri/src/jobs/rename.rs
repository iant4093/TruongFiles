//! Batch rename plans are recomputed on the worker before applying. The
//! revision covers the ordered paths, proposed names and observed metadata.
use crate::{
    commands::AppState,
    db::Database,
    error::{blocking, AppError, ResultOf},
    jobs::{Job, Progress},
    vfs::{local, ops, VfsUri},
};
use regex::{NoExpand, Regex, RegexBuilder};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{collections::HashMap, path::PathBuf};
use tauri::{ipc::Channel, AppHandle, State};

#[derive(Deserialize, Clone, Copy, Default)]
#[serde(rename_all = "snake_case")]
enum Case {
    #[default]
    Keep,
    Upper,
    Lower,
}
#[derive(Deserialize, Default)]
#[serde(deny_unknown_fields)]
struct Rule {
    find: String,
    replace: String,
    regex: bool,
    match_case: bool,
    prefix: String,
    suffix: String,
    counter: Option<Counter>,
    case: Case,
    include_extension: bool,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Counter {
    start: u32,
    width: u8,
    separator: String,
    first: bool,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Request {
    sources: Vec<VfsUri>,
    rule: Rule,
}
#[derive(Serialize)]
struct Row {
    from: String,
    to: String,
    issue: Option<String>,
}
#[derive(Serialize)]
pub struct Plan {
    rows: Vec<Row>,
    revision: String,
    changed: usize,
    conflicts: usize,
}
struct Checked {
    plan: Plan,
    changes: Vec<ops::Rename>,
}

fn invalid() -> AppError {
    AppError::InvalidLocation(
        "Select up to 10,000 files or folders from the same local folder.".into(),
    )
}
impl Rule {
    fn pattern(&self) -> ResultOf<Option<Regex>> {
        if [&self.find, &self.replace, &self.prefix, &self.suffix]
            .iter()
            .any(|s| s.len() > 512)
            || self
                .counter
                .as_ref()
                .is_some_and(|c| c.width > 10 || c.separator.len() > 32)
        {
            return Err(AppError::InvalidLocation(
                "The rename rule is too long.".into(),
            ));
        }
        if self.find.is_empty() {
            return Ok(None);
        }
        let pattern = if self.regex {
            self.find.clone()
        } else {
            regex::escape(&self.find)
        };
        RegexBuilder::new(&pattern).case_insensitive(!self.match_case).size_limit(1024*1024).build()
            .map(Some).map_err(|_|AppError::InvalidLocation("Check the regular expression. Look-around and backreferences in the pattern are unsupported.".into()))
    }
    fn apply(&self, name: &str, directory: bool, index: usize, pattern: Option<&Regex>) -> String {
        let (stem, ext) = local::name_parts(name, directory || self.include_extension);
        let changed = match pattern {
            None => stem.to_owned(),
            Some(re) if self.regex => re.replace_all(stem, self.replace.as_str()).into_owned(),
            Some(re) => re.replace_all(stem, NoExpand(&self.replace)).into_owned(),
        };
        let mut result = format!("{}{changed}{}", self.prefix, self.suffix);
        if let Some(counter) = &self.counter {
            let width = counter.width as usize;
            let n = format!("{:0width$}", u64::from(counter.start) + index as u64);
            let separator = if result.is_empty() {
                ""
            } else {
                &counter.separator
            };
            result = if counter.first {
                format!("{n}{separator}{result}")
            } else {
                format!("{result}{separator}{n}")
            };
        }
        let mut name = match self.case {
            Case::Keep => result,
            Case::Lower => result.to_lowercase(),
            Case::Upper => result.to_uppercase(),
        };
        name.push_str(ext);
        name
    }
}

fn plan(request: &Request, check: impl Fn() -> ResultOf<()>) -> ResultOf<Checked> {
    let sources = &request.sources;
    if sources.is_empty() || sources.len() > 10000 {
        return Err(invalid());
    }
    let pattern = request.rule.pattern()?;
    let folder = ops::parent(&local::native(&sources[0])?)?.to_owned();
    if !ops::regular(&folder)?.is_dir() {
        return Err(invalid());
    }
    let mut original: HashMap<String, PathBuf> = HashMap::new();
    let mut proposed = HashMap::<String, usize>::new();
    let mut rows = Vec::with_capacity(sources.len());
    let mut stamps = Vec::with_capacity(sources.len());
    let mut digest = Sha256::new();
    digest.update(folder.to_string_lossy().as_bytes());
    for (i, uri) in sources.iter().enumerate() {
        check()?;
        let path = local::native(uri)?;
        if ops::parent(&path)? != folder {
            return Err(invalid());
        }
        let from = ops::leaf(&path)?.to_owned();
        let meta = ops::regular(&path)?;
        if original.insert(from.to_lowercase(), path).is_some() {
            return Err(invalid());
        }
        let stamp = ops::Stamp::from(&meta);
        let mut to = request
            .rule
            .apply(&from, meta.is_dir(), i, pattern.as_ref());
        let mut issue = None;
        if to.chars().count() > 255 {
            to = to.chars().take(255).collect();
            issue = Some("Name too long".into());
        } else if to.is_empty() || local::safe_name(&to).is_err() {
            issue = Some("Invalid name".into());
        }
        *proposed.entry(to.to_lowercase()).or_default() += 1;
        digest.update(format!("{from:?} {to:?} {stamp:?}\n"));
        stamps.push(stamp);
        rows.push(Row { from, to, issue });
    }
    let mut changes = Vec::new();
    let mut conflicts = 0;
    for (row, stamp) in rows.iter_mut().zip(stamps) {
        check()?;
        let folded = row.to.to_lowercase();
        let to = folder.join(&row.to);
        if row.issue.is_none() {
            if proposed[&folded] > 1 {
                row.issue = Some("Duplicate name".into());
            } else if row.from != row.to && ops::existing(&to)?.is_some() {
                let ours = original.get(&folded).is_some_and(|p| {
                    p == &to || matches!((p.canonicalize(),to.canonicalize()),(Ok(a),Ok(b))if a==b)
                });
                if !ours {
                    row.issue = Some("Already exists".into())
                }
            }
        }
        if row.issue.is_some() {
            conflicts += 1;
        } else if row.from != row.to {
            changes.push(ops::Rename {
                from: folder.join(&row.from),
                to,
                stamp,
            });
        }
    }
    let plan = Plan {
        revision: format!("{:x}", digest.finalize()),
        changed: changes.len(),
        conflicts,
        rows,
    };
    Ok(Checked { plan, changes })
}
fn execute(db: &Database, request: &Request, revision: &str, job: &Job) -> ResultOf<String> {
    let checked = plan(request, || job.checkpoint())?;
    if checked.plan.revision != revision
        || checked.plan.conflicts != 0
        || checked.changes.is_empty()
    {
        return Err(AppError::Conflict(
            "Names or files have changed. Preview the selection again.".into(),
        ));
    }
    ops::rename_many(db, &checked.changes, job)?;
    let count = checked.changes.len();
    Ok(format!(
        "Renamed {count} {}",
        if count == 1 { "item" } else { "items" }
    ))
}
#[tauri::command]
pub async fn batch_rename_preview(request: Request) -> ResultOf<Plan> {
    blocking(move || Ok(plan(&request, || Ok(()))?.plan)).await
}
#[tauri::command]
pub async fn job_batch_rename(
    app: AppHandle,
    state: State<'_, AppState>,
    request: Request,
    revision: String,
    on_progress: Channel<Progress>,
) -> ResultOf<u64> {
    let data = state.data_dir.join("data");
    let label = super::Description::files("Batch rename", &request.sources, None, true);
    state
        .jobs
        .start(app, label, false, on_progress, move |job| {
            blocking(move || execute(&Database::open(&data)?, &request, &revision, &job))
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    fn fixture(files: &[&str]) -> (tempfile::TempDir, Database, Request) {
        let root = tempfile::tempdir().unwrap();
        let db = Database::open(root.path()).unwrap();
        let sources = files
            .iter()
            .map(|name| {
                let path = root.path().join(name);
                fs::write(&path, name.as_bytes()).unwrap();
                local::uri(&path).unwrap()
            })
            .collect();
        (
            root,
            db,
            Request {
                sources,
                rule: Rule::default(),
            },
        )
    }
    #[test]
    fn batch_rename_numbers_in_order_and_undo_handles_overlapping_names() {
        let (root, mut db, mut req) = fixture(&["File-1.jpg", "File-2.jpg", "File-3.jpg"]);
        req.rule = Rule {
            find: r"^(.+)-\d+$".into(),
            replace: "$1".into(),
            regex: true,
            counter: Some(Counter {
                start: 2,
                width: 1,
                separator: "-".into(),
                first: false,
            }),
            ..Default::default()
        };
        let p = plan(&req, || Ok(())).unwrap().plan;
        assert_eq!((p.changed, p.conflicts), (3, 0));
        execute(&db, &req, &p.revision, &Job::for_test()).unwrap();
        assert_eq!(
            fs::read_to_string(root.path().join("File-2.jpg")).unwrap(),
            "File-1.jpg"
        );
        assert_eq!(
            fs::read_to_string(root.path().join("File-4.jpg")).unwrap(),
            "File-3.jpg"
        );
        let undo = ops::peek(&db).unwrap().unwrap();
        fs::write(root.path().join("File-1.jpg"), b"outside").unwrap();
        assert!(ops::undo(&mut db, undo.id, false).is_err());
        assert_eq!(
            fs::read_to_string(root.path().join("File-1.jpg")).unwrap(),
            "outside"
        );
        fs::remove_file(root.path().join("File-1.jpg")).unwrap();
        ops::undo(&mut db, undo.id, false).unwrap();
        assert_eq!(
            fs::read_to_string(root.path().join("File-2.jpg")).unwrap(),
            "File-2.jpg"
        );
        assert!(!root.path().join("File-4.jpg").exists());
        assert!(ops::peek(&db).unwrap().is_none());
    }
    #[test]
    fn batch_rename_validates_collisions_cancellation_and_changed_sources() {
        let (root, db, mut req) = fixture(&["one.txt", "two.txt"]);
        req.rule = Rule {
            find: "^.+$".into(),
            replace: "merged".into(),
            regex: true,
            ..Default::default()
        };
        let p = plan(&req, || Ok(())).unwrap().plan;
        assert_eq!(p.conflicts, 2);
        assert!(execute(&db, &req, &p.revision, &Job::for_test()).is_err());
        req.rule = Rule {
            prefix: "x-".into(),
            ..Default::default()
        };
        fs::write(root.path().join("x-two.txt"), b"already here").unwrap();
        assert_eq!(plan(&req, || Ok(())).unwrap().plan.conflicts, 1);
        req.rule = Rule {
            suffix: "-copy".into(),
            ..Default::default()
        };
        let revision = plan(&req, || Ok(())).unwrap().plan.revision;
        let job = Job::for_test();
        job.cancel.cancel();
        assert!(matches!(
            execute(&db, &req, &revision, &job),
            Err(AppError::Cancelled(_))
        ));
        fs::write(
            root.path().join("one.txt"),
            b"updated source before execution",
        )
        .unwrap();
        assert!(matches!(
            execute(&db, &req, &revision, &Job::for_test()),
            Err(AppError::Conflict(_))
        ));
        assert!(root.path().join("two.txt").is_file());
        assert!(ops::peek(&db).unwrap().is_none());
    }
    #[test]
    fn batch_rename_case_only_dotfiles_literal_dollar_and_bad_pattern() {
        let (root, mut db, mut req) = fixture(&["report.TXT", ".env"]);
        req.rule.case = Case::Upper;
        let checked = plan(&req, || Ok(())).unwrap();
        assert_eq!(checked.plan.rows[0].to, "REPORT.TXT");
        assert_eq!(checked.plan.rows[1].to, ".ENV");
        execute(&db, &req, &checked.plan.revision, &Job::for_test()).unwrap();
        assert!(root.path().join(".ENV").is_file());
        let id = ops::peek(&db).unwrap().unwrap().id;
        ops::undo(&mut db, id, false).unwrap();
        req.rule = Rule {
            find: "report".into(),
            replace: "$1".into(),
            ..Default::default()
        };
        assert_eq!(plan(&req, || Ok(())).unwrap().plan.rows[0].to, "$1.TXT");
        req.rule.regex = true;
        req.rule.find = "(".into();
        assert!(plan(&req, || Ok(())).is_err());
        req.rule = Rule {
            prefix: "../".into(),
            ..Default::default()
        };
        assert_eq!(plan(&req, || Ok(())).unwrap().plan.conflicts, 2);
    }
}
