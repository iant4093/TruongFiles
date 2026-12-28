use super::*;
use crate::vfs::ops::{self, Mode};
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
};

#[derive(Clone)]
enum Endpoint {
    Native(PathBuf),
    Account(Remote),
}
impl Endpoint {
    fn item(uri: &VfsUri) -> ResultOf<Self> {
        match uri {
            VfsUri::Cloud { .. } => Ok(Self::Account(Remote::parse(uri)?)),
            _ => Ok(Self::Native(local::native(uri)?)),
        }
    }
    fn location(&self, dir: bool) -> ResultOf<String> {
        Ok(match self {
            Self::Account(target) => {
                if dir {
                    target.full()
                } else {
                    target.fs()
                }
            }
            Self::Native(path) => {
                let root = if dir {
                    path.as_path()
                } else {
                    ops::parent(path)?
                };
                format!(":local:{}", root.to_str().ok_or_else(invalid)?)
            }
        })
    }
    fn file(&self) -> ResultOf<&str> {
        match self {
            Self::Account(target) => Ok(&target.path),
            Self::Native(path) => ops::leaf(path),
        }
    }
    fn leaf(&self) -> ResultOf<&str> {
        match self {
            Self::Account(target) => target.leaf(),
            Self::Native(path) => ops::leaf(path),
        }
    }
    fn inside(&self, leaf: &str) -> ResultOf<Self> {
        match self {
            Self::Account(parent) => Ok(Self::Account(parent.child(leaf)?)),
            Self::Native(path) => {
                local::safe_name(leaf)?;
                Ok(Self::Native(path.join(leaf)))
            }
        }
    }
    fn available(
        &self,
        rc: &RcClient,
        policy: ConflictPolicy,
        dir: bool,
    ) -> ResultOf<Option<Self>> {
        match self {
            Self::Account(target) => Ok(rc.destination(target, policy, dir)?.map(Self::Account)),
            Self::Native(path) => Ok(ops::destination(path, policy, dir)?.map(Self::Native)),
        }
    }
    fn details(&self, rc: &RcClient) -> ResultOf<FileEntry> {
        match self {
            Self::Account(target) => {
                rc.require_account(&target.remote)?;
                rc.lookup(target)?.ok_or_else(missing)
            }
            Self::Native(path) => local::entry(path, ops::regular(path)?),
        }
    }
    fn digest(&self, rc: &RcClient, job: &mut Job) -> ResultOf<String> {
        match self {
            Self::Account(target) => {
                let mut args = target.args();
                args["hashType"] = "SHA-256".into();
                args["download"] = true.into();
                let value = rc.task("operations/hashsumfile", args, job, 0)?;
                value["hash"]
                    .as_str()
                    .filter(|sum| sum.len() == 64 && sum.bytes().all(|v| v.is_ascii_hexdigit()))
                    .map(str::to_ascii_lowercase)
                    .ok_or_else(invalid)
            }
            Self::Native(path) => ops::checksum(path, |_| job.checkpoint()),
        }
    }
}

impl RcClient {
    fn destination(
        &self,
        target: &Remote,
        policy: ConflictPolicy,
        dir: bool,
    ) -> ResultOf<Option<Remote>> {
        let name = target.leaf()?;
        self.require_account(&target.remote)?;
        let Some(old) = self.lookup(target)? else {
            return Ok(Some(target.clone()));
        };
        match policy {
            ConflictPolicy::Skip => Ok(None),
            ConflictPolicy::Overwrite if !dir && !old.is_dir => Ok(Some(target.clone())),
            ConflictPolicy::Overwrite => Err(conflict()),
            ConflictPolicy::AutoRename => {
                let (stem, ext) = local::name_parts(name, dir);
                for n in 2..=10_000 {
                    let proposed = target.sibling(&format!("{stem} ({n}){ext}"))?;
                    if self.lookup(&proposed)?.is_none() {
                        return Ok(Some(proposed));
                    }
                }
                Err(conflict())
            }
        }
    }
}

enum Reviewed {
    Download(ops::Stamp),
    Cloud(String),
}

struct CopyTask<'a> {
    src: &'a Endpoint,
    dst: &'a Endpoint,
    mode: Mode,
    replace: bool,
    local_prior: Option<&'a ops::Stamp>,
    offset: u64,
}
fn changed() -> AppError {
    AppError::Conflict(
        "The source changed or the copy couldn’t be verified. Both copies were kept.".into(),
    )
}
impl CopyTask<'_> {
    fn run(&self, rc: &RcClient, job: &mut Job, entry: &FileEntry) -> ResultOf<()> {
        let dir = entry.is_dir;
        let moving = self.mode == Mode::Move;
        let mut temporary = None;
        let mut staged = None;
        if let Endpoint::Native(path) = self.dst {
            if let Some(prior) = self.local_prior {
                if dir || !self.replace {
                    return Err(conflict());
                }
                ops::check_replacement(path, prior)?;
            } else if self.replace || ops::existing(path)?.is_some() {
                return Err(conflict());
            }
            let folder = tempfile::Builder::new()
                .prefix(".truongfiles-cloud-")
                .tempdir_in(ops::parent(path)?)?;
            let child = folder.path().join("payload");
            if dir {
                std::fs::create_dir(&child)?
            }
            temporary = Some(folder);
            staged = Some(Endpoint::Native(child));
        }
        let target = staged.as_ref().unwrap_or(self.dst);
        let mut remote_move = false;
        if let (Endpoint::Account(src), Endpoint::Account(dst)) = (self.src, target) {
            if src.remote.eq_ignore_ascii_case(&dst.remote) {
                let from = src.path.to_lowercase();
                let to = dst.path.to_lowercase();
                if from == to || dir && to.starts_with(&format!("{from}/")) {
                    return Err(AppError::InvalidLocation(
                        "Choose a different destination outside the source folder.".into(),
                    ));
                }
            }
            // Keep same-account moves native. Other accounts can have very
            // different capabilities. Copy, verify and recycle the original
            // using its own provider's recovery policy.
            remote_move = moving && src.remote == dst.remote;
        }
        if let Endpoint::Native(path) = self.src {
            if dir {
                for item in walkdir::WalkDir::new(path).follow_links(false) {
                    job.checkpoint()?;
                    let row = item.map_err(|err| AppError::Io(err.to_string()))?;
                    ops::regular(row.path())?;
                }
            }
        }
        if let (true, Endpoint::Account(src)) = (dir, self.src) {
            names::check_tree(rc, src, job)?;
        }
        let mut args = json!({"srcFs":self.src.location(dir)?,"dstFs":target.location(dir)?,
            "_config":{"Immutable":dir || !self.replace,"IgnoreTimes":!dir && self.replace,"CheckSum":false}});
        let method = if dir {
            args["createEmptySrcDirs"] = true.into();
            if remote_move {
                args["deleteEmptySrcDirs"] = true.into();
                "sync/move"
            } else {
                "sync/copy"
            }
        } else {
            args["srcRemote"] = self.src.file()?.into();
            args["dstRemote"] = target.file()?.into();
            if remote_move {
                "operations/movefile"
            } else {
                "operations/copyfile"
            }
        };
        rc.task(method, args, job, self.offset)?;
        job.checkpoint()?;
        if !dir && entry.size.is_some() && entry.size != target.details(rc)?.size {
            return Err(changed());
        }
        if moving && !remote_move {
            if dir {
                let compared=rc.task("operations/check",json!({"srcFs":self.src.location(true)?,"dstFs":target.location(true)?,"download":true}),job,self.offset)?;
                if compared["success"] != true {
                    return Err(changed());
                }
            } else if self.src.digest(rc, job)? != target.digest(rc, job)? {
                return Err(changed());
            }
            if self.src.details(rc)? != *entry {
                return Err(changed());
            }
        }
        job.checkpoint()?;
        if let (Some(Endpoint::Native(payload)), Endpoint::Native(path)) =
            (staged.as_ref(), self.dst)
        {
            ops::publish_path(payload, path, self.local_prior)?;
        }
        drop(temporary);
        if moving && !remote_move {
            job.checkpoint()?;
            if self.src.details(rc)? != *entry {
                return Err(changed());
            }
            match self.src {
                Endpoint::Native(path) => ops::delete(path, DeleteMode::Trash)?,
                Endpoint::Account(target) => trash(rc, target, entry, job)?,
            }
        }
        Ok(())
    }
}

fn trash(rc: &RcClient, path: &Remote, entry: &FileEntry, job: &mut Job) -> ResultOf<()> {
    let account = rc.require_account(&path.remote)?;
    if matches!(account.kind.as_str(), "drive" | "dropbox" | "onedrive") {
        // The setup whitelist enables Drive trash. Dropbox and OneDrive send
        // normal deletes to their recovery areas under the account policy.
        let method = if entry.is_dir {
            "operations/purge"
        } else {
            "operations/deletefile"
        };
        rc.task(method, path.args(), job, 0)?;
        return Ok(());
    }
    // Backends without a provider trash keep a recoverable sibling tree.
    // For bucket services the trash stays inside that same bucket.
    let root = if matches!(account.kind.as_str(), "s3" | "smb" | "memory") {
        path.path
            .split_once('/')
            .map(|(root, _)| format!("{root}/"))
            .ok_or_else(|| {
                AppError::Unsupported("A bucket or share can’t be moved to Trash.".into())
            })?
    } else {
        String::new()
    };
    let prefix = format!("{root}.TruongFiles-Trash");
    if path.path == prefix || path.path.starts_with(&format!("{prefix}/")) {
        return Err(AppError::Conflict(
            "This item is already in the cloud Trash folder.".into(),
        ));
    }
    let dest = Remote {
        remote: path.remote.clone(),
        path: format!(
            "{prefix}/{}/{}",
            uuid::Uuid::new_v4().simple(),
            path.leaf()?
        ),
    };
    CopyTask {
        src: &Endpoint::Account(path.clone()),
        dst: &Endpoint::Account(dest),
        mode: Mode::Move,
        replace: false,
        local_prior: None,
        offset: 0,
    }
    .run(rc, job, entry)
}

impl RcloneProvider {
    pub(crate) fn checksum(&self, uri: &VfsUri, job: &mut Job) -> ResultOf<String> {
        let target = Remote::parse(uri)?;
        let rc = self.client(&target)?;
        Endpoint::Account(target).digest(&rc, job)
    }
    pub(crate) fn remove(&self, uri: &VfsUri, mode: DeleteMode, job: &mut Job) -> ResultOf<()> {
        self.remove_checked(uri, mode, job, None)
    }
    pub(crate) fn remove_checked(
        &self,
        uri: &VfsUri,
        mode: DeleteMode,
        job: &mut Job,
        reviewed: Option<&crate::vfs::review::RemovalCheck>,
    ) -> ResultOf<()> {
        let path = Remote::parse(uri)?;
        path.leaf()?;
        let rc = self.client(&path)?;
        let entry = rc.lookup(&path)?.ok_or_else(missing)?;
        if let Some(reviewed) = reviewed {
            reviewed.check(&entry)?;
        }
        job.checkpoint()?;
        if matches!(mode, DeleteMode::Trash) {
            return trash(&rc, &path, &entry, job);
        }
        let account = rc.require_account(&path.remote)?;
        if matches!(account.kind.as_str(), "s3" | "smb" | "memory") && !path.path.contains('/') {
            return Err(AppError::Unsupported(
                "Delete individual objects inside a bucket or share.".into(),
            ));
        }
        let mut args = path.args();
        if account.kind == "drive" {
            args["fs"] = format!("{},use_trash=false:", path.remote).into();
        }
        let method = if entry.is_dir {
            "operations/purge"
        } else {
            "operations/deletefile"
        };
        rc.task(method, args, job, 0)?;
        Ok(())
    }
    pub(crate) fn rename_item(
        &self,
        from: &VfsUri,
        to: &VfsUri,
        policy: ConflictPolicy,
        job: &mut Job,
    ) -> ResultOf<()> {
        let src = Remote::parse(from)?;
        src.leaf()?;
        let dst = Remote::parse(to)?;
        if src == dst {
            return Ok(());
        }
        let rc = self.0.client()?;
        let mut checked = names::PathCheck::default();
        checked.check(&rc, &src)?;
        checked.check(&rc, &dst)?;
        let item = rc.lookup(&src)?.ok_or_else(missing)?;
        let dest = rc
            .destination(&dst, policy, item.is_dir)?
            .ok_or_else(conflict)?;
        CopyTask {
            src: &Endpoint::Account(src),
            dst: &Endpoint::Account(dest),
            mode: Mode::Move,
            replace: matches!(policy, ConflictPolicy::Overwrite),
            local_prior: None,
            offset: 0,
        }
        .run(&rc, job, &item)
    }
    pub(crate) fn upload_file(
        &self,
        path: &Path,
        to: &VfsUri,
        policy: ConflictPolicy,
        job: &mut Job,
    ) -> ResultOf<()> {
        let target = Remote::parse(to)?;
        let rc = self.client(&target)?;
        let source = Endpoint::Native(path.to_owned());
        let entry = source.details(&rc)?;
        if entry.is_dir {
            return Err(invalid());
        }
        let dst = rc
            .destination(&target, policy, false)?
            .ok_or_else(conflict)?;
        CopyTask {
            src: &source,
            dst: &Endpoint::Account(dst),
            mode: Mode::Copy,
            replace: matches!(policy, ConflictPolicy::Overwrite),
            local_prior: None,
            offset: 0,
        }
        .run(&rc, job, &entry)
    }
    pub(crate) fn write_bytes(&self, uri: &VfsUri, bytes: &[u8], replace: bool) -> ResultOf<()> {
        let folder = tempfile::tempdir()?;
        let file = folder.path().join("save");
        std::fs::write(&file, bytes)?;
        let policy = if replace {
            ConflictPolicy::Overwrite
        } else {
            ConflictPolicy::Skip
        };
        self.upload_file(
            &file,
            uri,
            policy,
            &mut Job::detached(CancellationToken::new()),
        )
    }
    // Re-read every reviewed name before the first write. Drive reuses a
    // single listing per parent during this pass. Each replacement gets a
    // second check immediately before the individual transfer.
    fn reviewed_batch(
        &self,
        sources: &[VfsUri],
        folder: &Endpoint,
        rules: &ops::TransferPolicy,
        job: &Job,
    ) -> ResultOf<HashMap<usize, Reviewed>> {
        let mut checked = self.conflict_probe(job.cancel.clone())?;
        let mut replacements = HashMap::new();
        let mut versions = Vec::new();
        for (i, uri) in sources.iter().enumerate() {
            job.checkpoint()?;
            let src = Endpoint::item(uri)?;
            let incoming_file = match &src {
                Endpoint::Native(path) => ops::regular(path)?.is_file(),
                Endpoint::Account(remote) => checked.source(remote)?.ok_or_else(missing)?.is_file(),
            };
            let target = folder.inside(src.leaf()?)?;
            let version = match target {
                Endpoint::Native(path) => {
                    if !matches!(src, Endpoint::Account(_)) {
                        return Err(invalid());
                    }
                    let Some(meta) = ops::existing(&path)? else {
                        continue;
                    };
                    if !incoming_file
                        || !meta.is_file()
                        || local::link(&meta)
                        || local::offline(&meta)
                        || meta.permissions().readonly()
                    {
                        return Err(conflict());
                    }
                    rules.check(&ops::local_version(&path, &meta))?;
                    Reviewed::Download(ops::Stamp::from(&meta))
                }
                Endpoint::Account(remote) => {
                    let Some(old) = checked.destination(&remote, &mut versions)? else {
                        continue;
                    };
                    if !incoming_file
                        || !old.is_file()
                        || matches!(&src, Endpoint::Account(from) if *from == remote)
                    {
                        return Err(conflict());
                    }
                    let version = versions.pop().ok_or_else(conflict)?;
                    rules.check(&version)?;
                    Reviewed::Cloud(version)
                }
            };
            replacements.insert(i, version);
        }
        rules.complete(replacements.len())?;
        Ok(replacements)
    }

    pub(crate) fn transfer(
        &self,
        sources: &[VfsUri],
        dir: &VfsUri,
        mode: Mode,
        rules: impl Into<ops::TransferPolicy>,
        job: &mut Job,
    ) -> ResultOf<String> {
        let rules = rules.into();
        if sources.is_empty() {
            return Err(invalid());
        }
        let mut seen = std::collections::HashSet::new();
        for uri in sources {
            job.checkpoint()?;
            ops::check_incoming_name(&mut seen, Endpoint::item(uri)?.leaf()?, rules.conflict)?;
        }
        let rc = self.0.client()?;
        let folder = Endpoint::item(dir)?;
        let replacing = matches!(rules.conflict, ConflictPolicy::Overwrite);
        if !folder.details(&rc)?.is_dir {
            return Err(invalid());
        }
        let reviewed = if replacing {
            self.reviewed_batch(sources, &folder, &rules, job)?
        } else {
            let mut checked = names::PathCheck::default();
            for uri in sources {
                job.checkpoint()?;
                let src = Endpoint::item(uri)?;
                if let Endpoint::Account(remote) = &src {
                    checked.check(&rc, remote)?;
                }
                if let Endpoint::Account(remote) = folder.inside(src.leaf()?)? {
                    checked.check(&rc, &remote)?;
                }
            }
            HashMap::new()
        };
        let mut offset = 0u64;
        let mut completed = 0;
        for (i, uri) in sources.iter().enumerate() {
            job.checkpoint()?;
            let src = Endpoint::item(uri)?;
            if matches!((&src, &folder), (Endpoint::Native(_), Endpoint::Native(_))) {
                return Err(invalid());
            }
            let entry = src.details(&rc)?;
            let candidate = folder.inside(src.leaf()?)?;
            if mode == Mode::Move
                && matches!((&src, &candidate),
                (Endpoint::Account(from),Endpoint::Account(to)) if from == to)
            {
                continue;
            }
            let mut local_prior = None;
            let (dst, replace) = if replacing {
                let approval = reviewed.get(&i);
                match (&candidate, approval) {
                    (Endpoint::Account(remote), expected) => {
                        let old = rc.lookup(remote)?;
                        match (old, expected) {
                            (None, None) => {}
                            (Some(item), Some(Reviewed::Cloud(version)))
                                if !entry.is_dir
                                    && !item.is_dir
                                    && ops::remote_version(
                                        &remote.uri(),
                                        item.size,
                                        item.modified_ms,
                                    ) == *version => {}
                            _ => return Err(conflict()),
                        }
                    }
                    (Endpoint::Native(_), Some(Reviewed::Download(prior))) => {
                        local_prior = Some(prior)
                    }
                    (Endpoint::Native(_), None) => {}
                    _ => return Err(conflict()),
                }
                (candidate, approval.is_some())
            } else {
                let Some(dst) = candidate.available(&rc, rules.conflict, entry.is_dir)? else {
                    continue;
                };
                (dst, false)
            };
            CopyTask {
                src: &src,
                dst: &dst,
                mode,
                replace,
                local_prior,
                offset,
            }
            .run(&rc, job, &entry)?;
            completed += 1;
            offset = offset.saturating_add(entry.size.unwrap_or(0));
            job.report(offset, None);
        }
        Ok(format!(
            "{completed} completed · {} skipped",
            sources.len() - completed
        ))
    }
}
