use super::{TRASH, open_archive, source, unpack};
use anyhow::{Context, Result, ensure};
use pstsmith::convert::{ManifestOptions, Output, mail::Converter};
use serde_json::Value;
use std::{collections::HashSet, path::Path};

fn add(converter: &mut Converter, meta: &Value, raw: &[u8]) -> Result<()> {
    let mut labels: Vec<&str> = meta["labels"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .map(|s| s.trim_start_matches('\\'))
        .collect();
    let folder = [
        ("Inbox", "Inbox"),
        ("Sent", "Sent Items"),
        ("Draft", "Drafts"),
        ("Drafts", "Drafts"),
        ("Spam", "Junk Email"),
        ("Trash", "Deleted Items"),
    ]
    .into_iter()
    .find(|(label, _)| labels.iter().any(|l| l.eq_ignore_ascii_case(label)))
    .map_or("Archive", |(_, name)| name);
    if let Some(flags) = meta["flags"].as_array() {
        if !flags.iter().any(|flag| flag == "\\Seen") {
            labels.push("Unread");
        }
    }
    // Supply GMVault metadata as a Takeout-style header on the conversion copy only.
    if labels.is_empty() {
        converter.add_eml(&[folder], raw)?;
    } else {
        let encoded = labels
            .into_iter()
            .map(|l| {
                let name = l.replace(['\r', '\n', '\0'], " ").replace('"', "'");
                format!("\"{name}\"")
            })
            .collect::<Vec<_>>()
            .join(", ");
        let mut message = format!("X-Gmail-Labels: {encoded}\r\n").into_bytes();
        message.extend_from_slice(raw);
        converter.add_eml(&[folder], &message)?;
    }
    Ok(())
}

pub fn export(input: &Path, dest: &Path, split: bool) -> Result<()> {
    ensure!(
        !dest.try_exists()?,
        "Destination already exists. Choose a new path."
    );
    let output = if split {
        Output::Directory(dest.into())
    } else {
        ensure!(
            dest.extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("pst")),
            "Choose a .pst filename or use --split with a new directory"
        );
        Output::File(dest.into())
    };
    let mut converter = Converter::create(output, &ManifestOptions::default())?;
    let mut count = 0u64;
    let mut stage = |key: &str, meta: &Value, raw: &[u8]| -> Result<()> {
        add(&mut converter, meta, raw).with_context(|| format!("Cannot convert message {key}"))?;
        count += 1;
        if count % 1000 == 0 {
            println!("{count} messages prepared");
        }
        Ok(())
    };
    if input.is_dir() {
        let mut seen = HashSet::new();
        for entry in walkdir::WalkDir::new(input)
            .into_iter()
            .filter_entry(|e| !e.file_name().eq_ignore_ascii_case(TRASH))
        {
            let e = entry?;
            if !e.file_type().is_file() {
                continue;
            }
            let name = e.file_name().to_string_lossy();
            ensure!(
                !name.ends_with(".crypt.gz") && !name.ends_with(".crypt"),
                "Encrypted file: {}",
                e.path().display()
            );
            let Some(key) = name
                .strip_suffix(".eml.gz")
                .or_else(|| name.strip_suffix(".eml"))
            else {
                continue;
            };
            if !seen.insert(key.to_owned()) {
                continue;
            }
            let (_, raw, meta) = source(e.path(), name.ends_with(".gz"), false)
                .with_context(|| format!("Reading {}", e.path().display()))?;
            stage(key, &meta, &raw)?;
        }
    } else {
        let c = open_archive(input)?;
        let mut stmt =
            c.prepare("select gm,meta,raw from mail where id not in (select id from deleted)")?;
        let mut rows = stmt.query([])?;
        while let Some(row) = rows.next()? {
            let key: String = row.get(0)?;
            let meta = serde_json::from_str(row.get_ref(1)?.as_str()?)?;
            let raw =
                unpack(row.get_ref(2)?.as_blob()?).with_context(|| format!("Reading {key}"))?;
            stage(&key, &meta, &raw)?;
        }
    }
    ensure!(count > 0, "No messages to export");
    println!("Writing {count} messages to {}", dest.display());
    let report = converter.finish().context(
        "PST conversion failed. For archives over 10 GB use --split with a new directory",
    )?;
    for warning in report.warnings() {
        eprintln!("Warning: {warning}");
    }
    ensure!(
        report.written() == count && report.skipped() == 0,
        "Expected {count} messages, wrote {}, skipped {}",
        report.written(),
        report.skipped()
    );
    println!(
        "Exported {count} messages to {} PST file(s)",
        report.outputs().len()
    );
    Ok(())
}
