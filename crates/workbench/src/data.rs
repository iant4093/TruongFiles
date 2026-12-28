//! Bounded conversion of delimited text, JSON object rows, and Parquet.
//! CSV/TSV cells stay strings so identifiers such as 00042 survive a round trip.
use crate::{pictures::extension, Error, Result};
use parquet::{
    basic::{Compression, LogicalType, Repetition, Type as Physical},
    data_type::{BoolType, ByteArray, ByteArrayType, DoubleType, Int64Type},
    file::{
        properties::WriterProperties,
        reader::{FileReader, SerializedFileReader},
        writer::SerializedFileWriter,
    },
    schema::types::Type,
};
use serde_json::{Map, Value};
use std::{
    collections::HashSet,
    fs::File,
    io::{BufWriter, Read, Write},
    path::Path,
    sync::Arc,
};

const MAX_COLUMNS: usize = 4096;
const MAX_CELLS: usize = 2_000_000;
const MAX_BYTES: u64 = 96 * 1024 * 1024;
fn invalid(s: &str) -> Error {
    Error::Invalid(s.into())
}
fn too_big() -> Error {
    invalid("This table is too large. Split it into smaller files before converting.")
}
fn check(cancel: &impl Fn() -> bool) -> Result<()> {
    if cancel() {
        Err(Error::Cancelled)
    } else {
        Ok(())
    }
}
struct Table {
    header: Vec<String>,
    rows: Vec<Vec<Value>>,
}
impl Table {
    fn new(header: Vec<String>) -> Result<Self> {
        let mut names = HashSet::new();
        if header.len() > MAX_COLUMNS {
            return Err(too_big());
        }
        if header.is_empty()
            || header.iter().any(|name| {
                name.trim().is_empty()
                    || !names.insert(name)
                    || name.len() > 8192
                    || name.contains('\0')
            })
        {
            return Err(invalid("Use unique, nonempty column names."));
        }
        Ok(Self {
            header,
            rows: Vec::new(),
        })
    }
    fn push(&mut self, row: Vec<Value>) -> Result<()> {
        if (self.rows.len() + 1).saturating_mul(self.header.len()) > MAX_CELLS {
            return Err(too_big());
        }
        if row.len() != self.header.len() {
            return Err(invalid("A row has an unexpected number of columns."));
        }
        self.rows.push(row);
        Ok(())
    }
    fn delimited(source: File, delimiter: u8, cancel: &impl Fn() -> bool) -> Result<Self> {
        let mut reader = csv::ReaderBuilder::new()
            .delimiter(delimiter)
            .from_reader(source);
        let mut table = Table::new(reader.headers()?.iter().map(str::to_owned).collect())?;
        for row in reader.records() {
            check(cancel)?;
            table.push(row?.iter().map(|s| Value::String(s.into())).collect())?;
        }
        Ok(table)
    }
    fn json(source: File, lines: bool, cancel: &impl Fn() -> bool) -> Result<Self> {
        let mut bytes = Vec::new();
        source.take(MAX_BYTES + 1).read_to_end(&mut bytes)?;
        if bytes.len() as u64 > MAX_BYTES {
            return Err(too_big());
        }
        let raw = bytes.strip_prefix(&[0xef, 0xbb, 0xbf]).unwrap_or(&bytes);
        let items = if lines {
            serde_json::Deserializer::from_slice(raw)
                .into_iter::<Value>()
                .collect::<serde_json::Result<Vec<_>>>()?
        } else {
            match serde_json::from_slice(raw)? {
                Value::Array(rows) => rows,
                record @ Value::Object(_) => vec![record],
                _ => return Err(invalid("Choose a JSON object or an array of objects.")),
            }
        };
        check(cancel)?;
        let mut names = Vec::new();
        let mut used = HashSet::new();
        for row in &items {
            let object = row
                .as_object()
                .ok_or_else(|| invalid("Every row in a JSON table must be an object."))?;
            for name in object.keys() {
                if used.insert(name) {
                    names.push(name.clone());
                }
                if names.len() > MAX_COLUMNS || names.len().saturating_mul(items.len()) > MAX_CELLS
                {
                    return Err(too_big());
                }
            }
        }
        drop(used);
        let mut table = Table::new(names)?;
        for row in items {
            check(cancel)?;
            let Value::Object(mut object) = row else {
                unreachable!()
            };
            let values = table
                .header
                .iter()
                .map(|name| object.swap_remove(name).unwrap_or_default())
                .collect();
            table.push(values)?;
        }
        Ok(table)
    }
    fn parquet(source: File, cancel: &impl Fn() -> bool) -> Result<Self> {
        let reader = SerializedFileReader::new(source)?;
        let meta = reader.metadata();
        let fields = meta.file_metadata().schema().get_fields();
        let mut table = Table::new(fields.iter().map(|f| f.name().to_owned()).collect())?;
        if (meta.file_metadata().num_rows() as usize).saturating_mul(fields.len()) > MAX_CELLS {
            return Err(too_big());
        }
        let bytes = meta
            .row_groups()
            .iter()
            .fold(0u64, |n, g| n.saturating_add(g.total_byte_size() as u64));
        if bytes > MAX_BYTES * 3 {
            return Err(too_big());
        }
        let is_json: Vec<_> = fields
            .iter()
            .map(|field| {
                matches!(
                    field.get_basic_info().logical_type_ref(),
                    Some(LogicalType::Json)
                )
            })
            .collect();
        for row in reader.get_row_iter(None)? {
            check(cancel)?;
            let mut values = Vec::with_capacity(fields.len());
            for (index, (_, field)) in row?.into_columns().into_iter().enumerate() {
                let mut v = field.to_json_value();
                if is_json.get(index) == Some(&true) {
                    if let Value::String(text) = &v {
                        v = serde_json::from_str(text)?;
                    }
                }
                values.push(v);
            }
            table.push(values)?;
        }
        Ok(table)
    }

    fn write_json<W: Write>(&self, out: W, cancel: &impl Fn() -> bool) -> Result<()> {
        let mut writer = BufWriter::new(out);
        writer.write_all(b"[\n")?;
        for (idx, row) in self.rows.iter().enumerate() {
            check(cancel)?;
            if idx > 0 {
                writer.write_all(b",\n")?;
            }
            writer.write_all(b"  ")?;
            let object: Map<String, Value> = self
                .header
                .iter()
                .cloned()
                .zip(row.iter().cloned())
                .collect();
            serde_json::to_writer(&mut writer, &object)?;
        }
        writer.write_all(b"\n]\n")?;
        writer.flush()?;
        Ok(())
    }
    fn write_delimited<W: Write>(
        &self,
        out: W,
        delimiter: u8,
        cancel: &impl Fn() -> bool,
    ) -> Result<()> {
        let mut writer = csv::WriterBuilder::new()
            .delimiter(delimiter)
            .from_writer(out);
        writer.write_record(&self.header)?;
        for row in &self.rows {
            check(cancel)?;
            writer.write_record(row.iter().map(|value| match value {
                Value::Null => String::new(),
                Value::String(s) => s.clone(),
                other => other.to_string(),
            }))?;
        }
        writer.flush()?;
        Ok(())
    }
    fn write_parquet<W: Write + Send>(&self, out: W, cancel: &impl Fn() -> bool) -> Result<()> {
        let kinds: Vec<_> = (0..self.header.len())
            .map(|col| Kind::infer(&self.rows, col))
            .collect();
        let fields = self
            .header
            .iter()
            .zip(&kinds)
            .map(|(name, kind)| {
                let (physical, logical) = match kind {
                    Kind::Boolean => (Physical::BOOLEAN, None),
                    Kind::Integer => (Physical::INT64, None),
                    Kind::Float => (Physical::DOUBLE, None),
                    Kind::Text => (Physical::BYTE_ARRAY, Some(LogicalType::String)),
                    Kind::Json => (Physical::BYTE_ARRAY, Some(LogicalType::Json)),
                };
                Type::primitive_type_builder(name, physical)
                    .with_repetition(Repetition::OPTIONAL)
                    .with_logical_type(logical)
                    .build()
                    .map(Arc::new)
            })
            .collect::<parquet::errors::Result<Vec<_>>>()?;
        let schema = Type::group_type_builder("TruongFiles")
            .with_fields(fields)
            .build()?;
        let settings = WriterProperties::builder()
            .set_compression(Compression::SNAPPY)
            .build();
        let mut writer = SerializedFileWriter::new(out, Arc::new(schema), Arc::new(settings))?;
        for block in self.rows.chunks(8192) {
            check(cancel)?;
            let mut group = writer.next_row_group()?;
            for (i, kind) in kinds.iter().enumerate() {
                check(cancel)?;
                let mut col = group
                    .next_column()?
                    .ok_or_else(|| invalid("Parquet column missing."))?;
                let levels = block
                    .iter()
                    .map(|r| i16::from(!r[i].is_null()))
                    .collect::<Vec<_>>();
                let values = block.iter().map(|r| &r[i]).filter(|v| !v.is_null());
                match kind {
                    Kind::Boolean => {
                        let data = values.filter_map(Value::as_bool).collect::<Vec<_>>();
                        col.typed::<BoolType>()
                            .write_batch(&data, Some(&levels), None)?;
                    }
                    Kind::Integer => {
                        let data = values.filter_map(Value::as_i64).collect::<Vec<_>>();
                        col.typed::<Int64Type>()
                            .write_batch(&data, Some(&levels), None)?;
                    }
                    Kind::Float => {
                        let data = values.filter_map(Value::as_f64).collect::<Vec<_>>();
                        col.typed::<DoubleType>()
                            .write_batch(&data, Some(&levels), None)?;
                    }
                    Kind::Text | Kind::Json => {
                        let data = values
                            .map(|v| match (kind, v) {
                                (Kind::Text, Value::String(s)) => ByteArray::from(s.as_str()),
                                _ => ByteArray::from(v.to_string().into_bytes()),
                            })
                            .collect::<Vec<_>>();
                        col.typed::<ByteArrayType>()
                            .write_batch(&data, Some(&levels), None)?;
                    }
                }
                col.close()?;
            }
            group.close()?;
        }
        writer.close()?;
        Ok(())
    }
}

#[derive(PartialEq, Copy, Clone)]
enum Kind {
    Boolean,
    Integer,
    Float,
    Text,
    Json,
}
impl Kind {
    fn infer(rows: &[Vec<Value>], col: usize) -> Self {
        let mut result = None;
        for row in rows {
            let current = match &row[col] {
                Value::Null => continue,
                Value::Bool(_) => Self::Boolean,
                Value::String(_) => Self::Text,
                Value::Number(number) if number.is_i64() => Self::Integer,
                Value::Number(number)
                    if number.as_f64().is_some_and(|n| {
                        n.is_finite()
                            && serde_json::Number::from_f64(n)
                                .is_some_and(|value| value.to_string() == number.to_string())
                    }) =>
                {
                    Self::Float
                }
                _ => Self::Json,
            };
            if result.is_some_and(|k| k != current) {
                return Self::Json;
            }
            result = Some(current);
        }
        result.unwrap_or(Self::Text)
    }
}

pub fn convert<W: Write + Send>(
    path: &Path,
    output: W,
    target: &str,
    cancel: impl Fn() -> bool,
) -> Result<()> {
    check(&cancel)?;
    let input = File::open(path)?;
    if input.metadata()?.len() > MAX_BYTES {
        return Err(too_big());
    }
    let table = match extension(path).as_str() {
        "csv" => Table::delimited(input, b',', &cancel)?,
        "tsv" => Table::delimited(input, b'\t', &cancel)?,
        "json" => Table::json(input, false, &cancel)?,
        "jsonl" | "ndjson" => Table::json(input, true, &cancel)?,
        "parquet" => Table::parquet(input, &cancel)?,
        _ => return Err(invalid("Unsupported table format.")),
    };
    check(&cancel)?;
    match target {
        "json" => table.write_json(output, &cancel),
        "csv" => table.write_delimited(output, b',', &cancel),
        "tsv" => table.write_delimited(output, b'\t', &cancel),
        "parquet" => table.write_parquet(output, &cancel),
        _ => Err(invalid("Unsupported table format.")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn roundtrip(input: &Path, target: &str) -> Vec<u8> {
        let mut out = Vec::new();
        convert(input, &mut out, target, || false).unwrap();
        out
    }
    #[test]
    fn delimited_text_keeps_identifiers_quotes_and_unicode() {
        let dir = tempfile::tempdir().unwrap();
        let input = dir.path().join("table.csv");
        fs::write(
            &input,
            "ID,display name,quote\n00042,Trương,\"one, two\"\n00017,🌱,\"a\nb\"\n",
        )
        .unwrap();
        let json: Value = serde_json::from_slice(&roundtrip(&input, "json")).unwrap();
        assert_eq!(json[0]["ID"], "00042");
        assert_eq!(json[0]["display name"], "Trương");
        assert_eq!(json[1]["quote"], "a\nb");
        let parquet = dir.path().join("résumé.parquet");
        let bytes = roundtrip(&input, "parquet");
        assert_eq!(&bytes[..4], b"PAR1");
        fs::write(&parquet, bytes).unwrap();
        let decoded: Value = serde_json::from_slice(&roundtrip(&parquet, "json")).unwrap();
        assert_eq!(decoded, json);
        let tsv = dir.path().join("table.tsv");
        fs::write(&tsv, roundtrip(&parquet, "tsv")).unwrap();
        assert_eq!(roundtrip(&tsv, "csv"), fs::read(&input).unwrap());
    }
    #[test]
    fn json_parquet_preserves_nullable_and_mixed_columns() {
        let dir = tempfile::tempdir().unwrap();
        let input = dir.path().join("table.json");
        let json = r#"[{"id":123,"ok":true,"ratio":0.25,"tags":[1,2],"x":18446744073709551616,"notes":null},
        {"id":-123,"ok":null,"ratio":1.25,"tags":{"name":"yes"},"x":"text","notes":null}]"#;
        fs::write(&input, json).unwrap();
        let parquet = dir.path().join("test.parquet");
        fs::write(&parquet, roundtrip(&input, "parquet")).unwrap();
        let result: Value = serde_json::from_slice(&roundtrip(&parquet, "json")).unwrap();
        assert_eq!(result, serde_json::from_str::<Value>(json).unwrap());
    }
    #[test]
    fn rejects_duplicate_columns_invalid_json_and_cancelled_tables() {
        let dir = tempfile::tempdir().unwrap();
        let bad = dir.path().join("test.csv");
        fs::write(&bad, "key,key\n1,2").unwrap();
        assert!(convert(&bad, Vec::new(), "json", || false).is_err());
        assert!(matches!(
            convert(&bad, Vec::new(), "json", || true),
            Err(Error::Cancelled)
        ));
        let bad = dir.path().join("test.json");
        fs::write(&bad, "[1,2,3]").unwrap();
        assert!(convert(&bad, Vec::new(), "tsv", || false).is_err());
    }
}
