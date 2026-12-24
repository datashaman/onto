//! CLI query output. MCP has its own response limits and encoding.
use super::*;
use datafusion::arrow::{csv as arrow_csv, json as arrow_json, util::display::{ArrayFormatter, FormatOptions}};
use datafusion::physical_plan::SendableRecordBatchStream;
use std::io::{self, BufWriter, Seek};
use unicode_width::UnicodeWidthStr;

pub(super) async fn query(o: &Ontology, pool: &Store, user: &str, purpose: &str, sql: &str, args: &[&str]) -> Result<()> {
    let (rest, format) = match args {
        [rest @ .., "--format", format @ ("table" | "csv" | "ndjson")] => (rest, *format),
        [.., "--format"] | [.., "--format", _] => return Err("expected --format table|csv|ndjson".into()),
        _ => (args, "table"),
    };
    let why = match rest {
        [] => "",
        [reason] if !matches!(*reason, "--at" | "--format") => reason.trim(),
        _ => return Err("expected [justification] [--format table|csv|ndjson] [--at VERSION]".into()),
    };
    let (s, df, inputs) = plan_query(o, pool, user, purpose, why, sql, None).await?;
    let mut stream = df.execute_stream().await?;
    let mut stdout = BufWriter::new(io::stdout().lock());
    // A table needs global widths. Identifier output must wait for a successful audit.
    let mut spool = tempfile::spooled_tempfile(1024 * 1024);
    let staged = format == "table" || !s.identifiers.is_empty();
    let dest: &mut dyn Write = if staged { &mut spool } else { &mut stdout };
    let mut widths = Vec::new();
    match format {
        "csv" => {
            let mut writer = arrow_csv::Writer::new(dest);
            writer.write(&RecordBatch::new_empty(stream.schema()))?;
            while let Some(batch) = stream.try_next().await? { writer.write(&batch)?; }
        }
        "ndjson" => {
            let mut writer = arrow_json::WriterBuilder::new().with_explicit_nulls(true)
                .build::<_, arrow_json::writer::LineDelimited>(dest);
            while let Some(batch) = stream.try_next().await? { writer.write(&batch)?; }
            writer.finish()?;
        }
        _ => widths = table_rows(&mut stream, dest).await?,
    }
    report_reads(pool, &s, user, purpose, why, "query", &inputs).await?;
    if staged {
        spool.rewind()?;
        if format == "table" {
            print_table(spool, &widths, &mut stdout)?;
        } else {
            io::copy(&mut spool, &mut stdout)?;
        }
    }
    stdout.flush()?;
    Ok(())
}

async fn table_rows(stream: &mut SendableRecordBatchStream, dest: &mut dyn Write) -> Result<Vec<usize>> {
    let mut rows = csv::Writer::from_writer(dest);
    let mut widths = vec![];
    let options = FormatOptions::default().with_display_error(true);
    while let Some(batch) = stream.try_next().await? {
        if widths.is_empty() {
            for field in batch.schema().fields() {
                widths.push(width(field.name()));
                rows.write_field(field.name())?;
            }
            rows.write_record(None::<&str>)?;
        }
        let cols = batch.columns().iter().map(|a| ArrayFormatter::try_new(a.as_ref(), &options)).collect::<std::result::Result<Vec<_>, _>>()?;
        for i in 0..batch.num_rows() {
            for (w, col) in widths.iter_mut().zip(&cols) {
                let cell = col.value(i).to_string();
                *w = (*w).max(width(&cell));
                rows.write_field(cell)?;
            }
            rows.write_record(None::<&str>)?;
        }
    }
    rows.flush()?;
    Ok(widths)
}

fn width(s: &str) -> usize {
    s.split('\n').map(UnicodeWidthStr::width).max().unwrap_or(0)
}

fn print_table(src: impl io::Read, widths: &[usize], out: &mut impl Write) -> Result<()> {
    let border = widths.iter().map(|w| "-".repeat(w + 2)).collect::<Vec<_>>().join("+");
    writeln!(out, "+{border}+")?;
    let mut reader = csv::ReaderBuilder::new().has_headers(false).from_reader(src);
    let mut row = csv::StringRecord::new();
    let mut header = true;
    while reader.read_record(&mut row)? {
        let mut lines = row.iter().map(|cell| cell.split('\n').peekable()).collect::<Vec<_>>();
        loop {
            write!(out, "|")?;
            for (col, w) in lines.iter_mut().zip(widths) {
                let text = col.next().unwrap_or_default();
                write!(out, " {text}{:pad$} |", "", pad = w - text.width())?;
            }
            writeln!(out)?;
            if lines.iter_mut().all(|col| col.peek().is_none()) { break; }
        }
        if header {
            writeln!(out, "+{border}+")?;
            header = false;
        }
    }
    writeln!(out, "+{border}+")?;
    Ok(())
}
