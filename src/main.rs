use anyhow::{Context, Result, bail, ensure};
use flate2::{Compression, read::MultiGzDecoder, write::GzEncoder};
use mail_parser::{Address, MessageParser, MimeHeaders};
use rusqlite::{Connection, OpenFlags, params, params_from_iter};
use serde_json::{Value, json};
use std::{
    env, fs,
    io::{Read, Write},
    path::Path,
    process::Command,
};
use tiny_http::{Header, Response, Server};

fn addresses(a: Option<&Address>) -> String {
    a.into_iter()
        .flat_map(|a| a.iter())
        .map(|a| match (a.name(), a.address()) {
            (Some(n), Some(e)) => format!("{n} <{e}>"),
            (n, e) => n.or(e).unwrap_or_default().into(),
        })
        .collect::<Vec<String>>()
        .join(", ")
}
fn unpack(data: &[u8]) -> Result<Vec<u8>> {
    let mut raw = Vec::new();
    MultiGzDecoder::new(data).read_to_end(&mut raw)?;
    Ok(raw)
}
fn source(path: &Path, gz: bool, store: bool) -> Result<(Vec<u8>, Vec<u8>, Value)> {
    let bytes = fs::read(path)?;
    let (packed, raw, meta) = if gz {
        let raw = unpack(&bytes)?;
        (
            if store { bytes } else { vec![] },
            raw,
            path.with_extension("").with_extension("meta"),
        )
    } else {
        let mut enc = GzEncoder::new(Vec::new(), Compression::fast());
        if store {
            enc.write_all(&bytes)?;
        }
        (enc.finish()?, bytes, path.with_extension("meta"))
    };
    let v = if meta.try_exists()? {
        serde_json::from_slice(&fs::read(meta)?)?
    } else {
        Value::Null
    };
    Ok((packed, raw, v))
}
fn index_parts(c: &Connection, id: i64, m: &mail_parser::Message<'_>) -> Result<()> {
    for (part, a) in m.attachments().enumerate() {
        c.prepare_cached("insert into attachments values(?,?,?,?)")?
            .execute(params![
                id,
                part,
                a.attachment_name().unwrap_or("attachment"),
                a.contents().len()
            ])?;
    }
    Ok(())
}

fn upgrade(c: &mut Connection) -> Result<()> {
    let tx = c.transaction()?;
    tx.execute_batch("create table attachments(mail_id integer,part integer,name text,bytes integer,primary key(mail_id,part)) without rowid;
 create index attachment_size on attachments(bytes,mail_id);")?;
    {
        let mut stmt = tx.prepare("select id,raw from mail where files!='[]'")?;
        let mut rows = stmt.query([])?;
        while let Some(row) = rows.next()? {
            let raw = unpack(&row.get::<_, Vec<u8>>(1)?)?;
            let m = MessageParser::default()
                .parse(&raw)
                .context("Invalid archived mail")?;
            index_parts(&tx, row.get(0)?, &m)?;
        }
    }
    tx.execute_batch("pragma user_version=1")?;
    tx.commit()?;
    Ok(())
}

fn needs_upgrade(c: &Connection) -> Result<bool> {
    Ok(c.query_row("pragma user_version", [], |r| r.get::<_, i64>(0))? == 0)
}
fn import(root: &Path, db: &Path) -> Result<()> {
    ensure!(root.is_dir(), "Expected an export directory");
    scan(root, &mut Connection::open(db)?, None)
}
type Sources = std::collections::HashMap<i64, std::path::PathBuf>;
fn scan(root: &Path, c: &mut Connection, mut paths: Option<&mut Sources>) -> Result<()> {
    let version: i64 = c.query_row("pragma application_id", [], |r| r.get(0))?;
    ensure!(
        version == 474001
            || (version == 0
                && c.query_row("select count(*) from sqlite_master", [], |r| r
                    .get::<_, i64>(0))?
                    == 0),
        "Unrelated database"
    );
    c.execute_batch("pragma cache_size=-65536;
 begin;
 pragma application_id=474001;
 create table if not exists mail(id integer primary key,gm text unique,stamp integer,sender text,recipients text,subject text,body text,files text,meta text,raw blob);
 create index if not exists chronology on mail(stamp,id);
 create table if not exists tags(name text,id integer,primary key(name,id)) without rowid;
 create index if not exists by_id on tags(id);
 create virtual table if not exists search using fts5(sender,recipients,subject,body,content='mail',content_rowid='id');
 commit;")?;
    if needs_upgrade(&c)? {
        upgrade(c)?;
    }
    let (mut added, mut skipped, mut failed) = (0, 0, 0);
    let mut tx = c.transaction()?;
    let folder_mode = paths.is_some();
    for item in walkdir::WalkDir::new(root)
        .into_iter()
        .filter_entry(|e| folder_mode || !e.file_name().eq_ignore_ascii_case(TRASH))
    {
        let e = match item {
            Ok(e) => e,
            Err(err) => {
                eprintln!("{err}");
                failed += 1;
                continue;
            }
        };
        if !e.file_type().is_file() {
            continue;
        }
        let path = e.path();
        let name = e.file_name().to_string_lossy();
        let gz = name.ends_with(".eml.gz");
        let Some(key) = name
            .strip_suffix(".eml.gz")
            .or_else(|| name.strip_suffix(".eml"))
        else {
            if name.ends_with(".crypt.gz") || name.ends_with(".crypt") {
                failed += 1;
                eprintln!("Encrypted: {}", path.display())
            }
            continue;
        };
        if tx
            .prepare_cached("select 1 from mail where gm=?")?
            .exists([key])?
        {
            skipped += 1;
            continue;
        }
        let (packed, raw, v) = match source(path, gz, paths.is_none()) {
            Ok(x) => x,
            Err(err) => {
                failed += 1;
                eprintln!("{}: {err}", path.display());
                continue;
            }
        };
        let Some(m) = MessageParser::default().parse(&raw) else {
            failed += 1;
            eprintln!("Cannot parse {}", path.display());
            continue;
        };
        let stamp = v["internal_date"]
            .as_i64()
            .or_else(|| m.date().map(|d| d.to_timestamp()))
            .unwrap_or_default();
        let recipients = [m.to(), m.cc(), m.bcc()]
            .into_iter()
            .flatten()
            .map(|a| addresses(Some(a)))
            .collect::<Vec<_>>()
            .join(", ");
        let body = (0..m.text_body_count())
            .filter_map(|i| m.body_text(i))
            .collect::<Vec<_>>()
            .join("\n");
        let files = m
            .attachments()
            .map(|a| a.attachment_name().unwrap_or("attachment"))
            .collect::<Vec<_>>();
        tx.prepare_cached("insert into mail(gm,stamp,sender,recipients,subject,body,files,meta,raw) values(?,?,?,?,?,?,?,?,?)")?.execute(params![key,stamp,addresses(m.from()),recipients,m.subject().or(v["subject"].as_str()).unwrap_or(""),body,json!(files).to_string(),v.to_string(),packed])?;
        let id = tx.last_insert_rowid();
        if let Some(map) = paths.as_mut() {
            map.insert(id, path.to_owned());
            if is_trash(path) {
                tx.execute(
                    "insert into deleted values(?,?)",
                    params![id, file_stamp(path)?],
                )?;
            }
        }
        index_parts(&tx, id, &m)?;
        tx.prepare_cached("insert into search(rowid,sender,recipients,subject,body) select id,sender,recipients,subject,body from mail where id=?")?.execute([id])?;
        for label in v["labels"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
        {
            tx.prepare_cached("insert or ignore into tags values(?,?)")?
                .execute(params![label.trim_start_matches('\\'), id])?;
        }
        added += 1;
        if added % 500 == 0 {
            tx.commit()?;
            println!("{added} imported");
            tx = c.transaction()?;
        }
    }
    tx.commit()?;
    println!("{added} imported, {skipped} already present, {failed} failed");
    if paths.is_some() {
        ensure!(
            added > 0 || failed == 0,
            "No readable messages in this folder"
        );
        return Ok(());
    }
    ensure!(failed == 0, "Some files could not be imported");
    Ok(())
}
const TRASH: &str = ".gmvault-trash";
fn is_trash(path: &Path) -> bool {
    path.parent()
        .and_then(Path::file_name)
        .is_some_and(|n| n.eq_ignore_ascii_case(TRASH))
}
fn sidecar(path: &Path) -> std::path::PathBuf {
    if path.extension().is_some_and(|x| x == "gz") {
        path.with_extension("").with_extension("meta")
    } else {
        path.with_extension("meta")
    }
}
fn move_message(path: &Path, root: &Path, delete: bool) -> Result<std::path::PathBuf> {
    ensure!(
        is_trash(path) != delete && path.symlink_metadata()?.is_file(),
        "Message changed"
    );
    let parent = path.parent().context("No parent")?;
    let target = if delete {
        parent.join(TRASH)
    } else {
        parent
            .parent()
            .context("Missing original directory")?
            .to_owned()
    };
    ensure!(parent.canonicalize()?.starts_with(root), "Outside archive");
    if delete && !target.try_exists()? {
        fs::create_dir(&target)?;
    }
    ensure!(
        target.symlink_metadata()?.is_dir() && target.canonicalize()?.starts_with(root),
        "Unsafe destination"
    );
    let dest = target.join(path.file_name().context("Missing filename")?);
    let meta = sidecar(path);
    let dest_meta = sidecar(&dest);
    let other = if dest.extension().is_some_and(|x| x == "gz") {
        dest.with_extension("")
    } else {
        dest.with_extension("eml.gz")
    };
    for file in [&dest, &dest_meta, &other] {
        ensure!(
            matches!(file.symlink_metadata(),Err(e) if e.kind()==std::io::ErrorKind::NotFound),
            "Destination already in use"
        );
    }
    let paired = meta.try_exists()?;
    if paired {
        ensure!(meta.symlink_metadata()?.is_file(), "Invalid metadata");
        fs::rename(&meta, &dest_meta)?;
    }
    if let Err(e) = fs::rename(path, &dest) {
        if paired {
            fs::rename(&dest_meta, &meta).context("Could not roll back metadata move")?;
        }
        return Err(e.into());
    }
    Ok(dest)
}

fn change(
    c: &Connection,
    paths: &mut Sources,
    root: Option<&Path>,
    id: i64,
    delete: bool,
) -> Result<()> {
    let tx = c.unchecked_transaction()?;
    let sql = if delete {
        "insert into deleted(id) select id from mail where id=?"
    } else {
        "delete from deleted where id=?"
    };
    ensure!(tx.execute(sql, [id])? == 1, "Message state changed");
    if let Some(root) = root {
        let path = paths.get_mut(&id).context("Unknown message")?;
        if delete {
            tx.execute(
                "update deleted set stamp=? where id=?",
                params![file_stamp(path)?, id],
            )?;
        }
        let dest = move_message(path, root, delete)?;
        if let Err(e) = tx.commit() {
            move_message(&dest, root, !delete)?;
            return Err(e.into());
        }
        *path = dest;
    } else {
        tx.commit()?;
    }
    Ok(())
}
// Reject confirmations from a stale tab, even if the Trash count is unchanged.
fn revision(c: &Connection) -> Result<String> {
    let version: i64 = c.query_row("pragma data_version", [], |r| r.get(0))?;
    Ok(format!("{}-{version}", c.total_changes()))
}

fn remove_rows(c: &Connection, id: i64) -> Result<()> {
    // FTS5 external content needs the original indexed text for deletion.
    c.prepare_cached(
        "insert into search(search,rowid,sender,recipients,subject,body)
 select 'delete',id,sender,recipients,subject,body from mail
 where id =?1",
    )?
    .execute([id])?;
    for sql in [
        "delete from attachments where mail_id =?1",
        "delete from tags where id =?1",
        "delete from mail where id =?1",
        "delete from deleted where id=?1",
    ] {
        c.prepare_cached(sql)?.execute([id])?;
    }
    Ok(())
}
fn file_stamp(path: &Path) -> Result<String> {
    let file = path.symlink_metadata()?;
    let meta = sidecar(path);
    let pair = if meta.try_exists()? {
        let m = meta.symlink_metadata()?;
        Some((m.len(), m.modified()?))
    } else {
        None
    };
    Ok(format!("{}:{:?}:{pair:?}", file.len(), file.modified()?))
}
fn check_file(path: &Path, root: &Path) -> Result<()> {
    ensure!(
        is_trash(path)
            && path.starts_with(root)
            && path.symlink_metadata()?.is_file()
            && path.canonicalize()? == path,
        "Unsafe or changed Trash file"
    );
    Ok(())
}
fn purge(
    c: &mut Connection,
    paths: &mut Sources,
    root: Option<&Path>,
    expected: &str,
) -> Result<()> {
    let tx = c.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    ensure!(revision(&tx)? == expected, "Trash changed");
    let ids = tx
        .prepare("select id from deleted")?
        .query_map([], |r| r.get::<_, i64>(0))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    let Some(root) = root else {
        for id in ids {
            remove_rows(&tx, id)?;
        }
        tx.commit()?;
        return Ok(());
    };
    tx.commit()?;
    // Validate the whole selection first. Never recursively remove a directory.
    let mut files = Vec::with_capacity(ids.len());
    for id in ids {
        let path = paths.get(&id).context("Missing Trash path")?;
        check_file(path, root)?;
        let stamp: String = c
            .prepare_cached("select stamp from deleted where id=?")?
            .query_row([id], |r| r.get(0))?;
        ensure!(
            stamp == file_stamp(path)?,
            "Trash file changed since indexing"
        );
        let meta = sidecar(path);
        let paired = meta.try_exists()?;
        if paired {
            check_file(&meta, root)?;
        }
        files.push((id, paired, stamp));
    }
    // Filesystem changes cannot be rolled back. Commit each success independently.
    for (id, paired, stamp) in files {
        let path = &paths[&id];
        check_file(path, root)?;
        ensure!(
            stamp == file_stamp(path)?,
            "Trash file changed during deletion"
        );
        let tx = c.transaction()?;
        remove_rows(&tx, id)?;
        if paired {
            let meta = sidecar(path);
            check_file(&meta, root)?;
            fs::remove_file(meta)?;
        }
        fs::remove_file(path)?;
        tx.commit()?;
        paths.remove(&id);
    }
    Ok(())
}
// Reparse the original only when the user requests a preview or download.
fn message_bytes(c: &Connection, paths: Option<&Sources>, id: i64) -> Result<Vec<u8>> {
    if let Some(map) = paths {
        let path = map.get(&id).context("Missing source")?;
        ensure!(path.symlink_metadata()?.is_file(), "Source changed");
        let bytes = fs::read(path)?;
        if path.extension().is_some_and(|x| x == "gz") {
            unpack(&bytes)
        } else {
            Ok(bytes)
        }
    } else {
        unpack(&c.query_row("select raw from mail where id=?", [id], |r| {
            r.get::<_, Vec<u8>>(0)
        })?)
    }
}

fn preview(raw: &[u8]) -> Result<Value> {
    use base64::{Engine, engine::general_purpose::STANDARD};
    let m = MessageParser::default()
        .parse(raw)
        .context("Invalid mail")?;
    let html = m
        .html_body
        .iter()
        .filter_map(|&id| match &m.parts.get(id as usize)?.body {
            mail_parser::PartType::Html(body) => Some(body.as_ref()),
            _ => None,
        })
        .collect::<Vec<_>>()
        .join("<br>");
    let mut images = std::collections::BTreeMap::new();
    if !html.is_empty() {
        for part in &m.parts {
            let Some(kind) = part.content_type() else {
                continue;
            };
            if !kind.ctype().eq_ignore_ascii_case("image") {
                continue;
            }
            let subtype = kind.subtype().unwrap_or("").to_ascii_lowercase();
            if !matches!(
                subtype.as_str(),
                "png" | "jpeg" | "jpg" | "gif" | "webp" | "avif" | "bmp" | "apng"
            ) {
                continue;
            }
            let cid = part
                .content_id()
                .map(|id| format!("cid:{}", id.trim_matches(['<', '>'])));
            for key in [cid.as_deref(), part.content_location()]
                .into_iter()
                .flatten()
            {
                images.entry(key.to_owned()).or_insert_with(|| {
                    format!(
                        "data:image/{subtype};base64,{}",
                        STANDARD.encode(part.contents())
                    )
                });
            }
        }
    }
    Ok(json!({"html":html,"images":images}))
}

fn settings_path() -> Result<std::path::PathBuf> {
    #[cfg(windows)]
    let base = env::var_os("APPDATA").map(std::path::PathBuf::from);
    #[cfg(not(windows))]
    let base = env::var_os("XDG_CONFIG_HOME")
        .map(std::path::PathBuf::from)
        .or_else(|| env::home_dir().map(|home| home.join(".config")));
    Ok(base
        .filter(|dir| dir.is_absolute())
        .context("Missing user settings directory")?
        .join("gmvault-web")
        .join("settings.json"))
}

fn read_settings() -> Result<Value> {
    let path = settings_path()?;
    if !path.try_exists()? {
        return Ok(json!({"render":false,"external":false}));
    }
    let value: Value = serde_json::from_slice(&fs::read(path)?)?;
    Ok(json!({"render":value["render"]==true,"external":value["external"]==true}))
}

fn save_settings(render: bool, external: bool) -> Result<()> {
    let path = settings_path()?;
    fs::create_dir_all(path.parent().unwrap())?;
    fs::write(
        path,
        serde_json::to_vec(&json!({"render":render,"external":external}))?,
    )?;
    Ok(())
}

type Reply = (&'static str, Vec<u8>, Option<String>);
fn api(c: &Connection, paths: Option<&Sources>, url: &str, token: &str) -> Result<Reply> {
    let (route, query) = url.split_once('?').unwrap_or((url, ""));
    let args =
        url::form_urlencoded::parse(query.as_bytes()).collect::<std::collections::HashMap<_, _>>();
    let arg = |k: &str| args.get(k).map(|v| v.as_ref()).unwrap_or("");
    let id = arg("id").parse::<i64>().unwrap_or(0);
    let value=match route{
 "/"=>return Ok(("text/html; charset=utf-8",include_bytes!("index.html").to_vec(),None)),
 "/labels"=>{
 let mut s=c.prepare("select name,count(*) from tags where id not in (select id from deleted) group by name order by name collate nocase")?;
 let labels=s.query_map([],|r|Ok(json!([r.get::<_,String>(0)?,r.get::<_,i64>(1)?])))?.collect::<rusqlite::Result<Vec<_>>>()?;
 json!({"revision":revision(c)?,"token":token,"trash":c.query_row("select count(*) from deleted",[],|r|r.get::<_,i64>(0))?,"total":c.query_row("select count(*) from mail where id not in (select id from deleted)",[],|r|r.get::<_,i64>(0))?,"labels":labels})
 },
 "/list"=>{
 let mut sql="select id,stamp,sender,subject,substr(body,1,160),files!='[]' from mail where 1".to_string();
 sql.push_str(if arg("trash")=="1"{" and id in (select id from deleted)"}else{" and id not in (select id from deleted)"});
 let mut p=Vec::new();
 for (key,clause) in [("since"," and stamp>=?"),("before"," and stamp<?")]{
 if !arg(key).is_empty(){
 sql.push_str(clause);
 p.push(arg(key).parse::<i64>()?.to_string());
 }
 }
 if !arg("q").trim().is_empty(){
 sql.push_str(" and id in (select rowid from search where search match ?)");
 p.push(arg("q").split_whitespace().map(|w|format!("\"{}\"",w.replace('"',"\"\""))).collect::<Vec<_>>().join(" "));
 }
 if !arg("label").is_empty(){sql.push_str(" and id in (select id from tags where name=?)");p.push(arg("label").to_string());}
 let name=arg("filename").trim();
 if arg("has")=="no" {
 sql.push_str(" and files='[]'");
 }else if arg("has")=="yes" || !name.is_empty() || !arg("min").is_empty() || !arg("max").is_empty(){
 sql.push_str(" and id in (select mail_id from attachments where 1");
 if !name.is_empty(){
 sql.push_str(" and instr(lower(name),lower(?))>0");
 p.push(name.to_string());
 }
 for (key,clause) in [("min"," and bytes>=?"),("max"," and bytes<=?")]{
 if !arg(key).is_empty(){
 sql.push_str(clause);
 p.push(arg(key).parse::<u64>()?.to_string());
 }
 }
 sql.push(')');
 }
 sql.push_str(" order by stamp desc,id desc limit 51 offset ?");
 p.push(arg("offset").parse::<u32>().unwrap_or(0).to_string());
 let mut s=c.prepare(&sql)?;
 let rows=s.query_map(params_from_iter(p),|r|Ok(json!({"id":r.get::<_,i64>(0)?,"date":r.get::<_,i64>(1)?,"from":r.get::<_,String>(2)?,"subject":r.get::<_,String>(3)?,"snippet":r.get::<_,String>(4)?,"files":r.get::<_,bool>(5)?})))?.collect::<rusqlite::Result<Vec<_>>>()?;
 json!(rows)
 },
 "/message"=>c.query_row("select recipients,body,(select json_group_array(json_object('name',name,'bytes',bytes) order by part) from attachments where mail_id=mail.id),(select group_concat(name,', ') from tags where id=mail.id) from mail where id=?",[id],|r|Ok(json!({"to":r.get::<_,String>(0)?,"body":r.get::<_,String>(1)?,"files":r.get::<_,String>(2)?,"labels":r.get::<_,Option<String>>(3)?})))?,
 "/preview"=>preview(&message_bytes(c,paths,id)?)?,
 "/download"=>{
 let raw=message_bytes(c,paths,id)?;
 let (data,name)=if arg("part").is_empty(){(raw,format!("message-{id}.eml"))}else{
 let m=MessageParser::default().parse(&raw).context("Invalid mail")?;
 let a=m.attachment(arg("part").parse()?).context("Missing attachment")?;
 (a.contents().to_vec(),a.attachment_name().unwrap_or("attachment").chars().map(|x|if x.is_ascii_alphanumeric()||"._- ".contains(x){x}else{'_'}).collect())};
 return Ok(("application/octet-stream",data,Some(name)))
 },
 _=>bail!("Unknown route")
 };
    Ok(("application/json", serde_json::to_vec(&value)?, None))
}
fn serve(db: &Path, open: bool) -> Result<()> {
    let mut paths = Sources::new();
    let folder = db.is_dir();
    let root = if folder {
        Some(db.canonicalize()?)
    } else {
        None
    };
    let mut writable = true;
    let mut c = if folder {
        println!("Building temporary search index for {}…", db.display());
        let mut tmp = Connection::open("")?;
        tmp.execute_batch("create temp table deleted(id integer primary key,stamp text)")?;
        let base = root.as_ref().unwrap();
        ensure!(
            !base
                .file_name()
                .is_some_and(|n| n.eq_ignore_ascii_case(TRASH)),
            "Open the parent archive to restore trash"
        );
        scan(base, &mut tmp, Some(&mut paths))?;

        tmp
    } else {
        let c = Connection::open_with_flags(db, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
        ensure!(
            c.query_row("pragma application_id", [], |r| r.get::<_, i64>(0))? == 474001,
            "Expected a gmvault-web database"
        );
        if needs_upgrade(&c)? {
            println!("Indexing attachments once before opening the archive…");
            upgrade(&mut Connection::open_with_flags(
                db,
                OpenFlags::SQLITE_OPEN_READ_WRITE,
            )?)?;
        }
        match Connection::open_with_flags(db, OpenFlags::SQLITE_OPEN_READ_WRITE) {
            Ok(rw) => {
                rw.execute_batch("create table if not exists deleted(id integer primary key)")?;
                rw
            }
            Err(_) => {
                writable = false;
                if !c.table_exists(None, "deleted")? {
                    c.execute_batch("create temp table deleted(id integer primary key)")?;
                }
                c
            }
        }
    };
    let token: String = c.query_row("select hex(randomblob(24))", [], |r| r.get(0))?;
    let server = Server::http("127.0.0.1:8787")
        .or_else(|_| Server::http("127.0.0.1:0"))
        .map_err(|e| anyhow::anyhow!("{e}"))?;
    let host = server.server_addr().to_string();
    let url = format!("http://{host}/");
    println!("Open {url} — keep this console open. Close it or press Ctrl+C to stop.");
    if open {
        #[cfg(windows)]
        let _ = Command::new("explorer.exe").arg(url).spawn();
        #[cfg(not(windows))]
        let _ = Command::new(if cfg!(target_os = "macos") {
            "open"
        } else {
            "xdg-open"
        })
        .arg(url)
        .spawn();
    }
    for req in server.incoming_requests() {
        let post = req.method() == &tiny_http::Method::Post;
        let valid = (post || req.method() == &tiny_http::Method::Get)
            && req
                .headers()
                .iter()
                .any(|h| h.field.equiv("Host") && h.value.as_str() == host)
            && !req.headers().iter().any(|h| {
                h.field.equiv("Sec-Fetch-Site")
                    && matches!(h.value.as_str(), "cross-site" | "same-site")
            });
        if !valid {
            let _ = req.respond(Response::empty(403));
            continue;
        }
        if post {
            let header = |key: &'static str, val: &str| {
                req.headers()
                    .iter()
                    .any(|h| h.field.equiv(key) && h.value.as_str() == val)
            };
            if (!writable && req.url() != "/settings")
                || !header("Origin", &format!("http://{host}"))
                || !header("X-Vault-Token", &token)
            {
                let _ = req.respond(Response::empty(403));
                continue;
            }
            if req.url() == "/settings" {
                let status = if !(header("X-Render", "1") || header("X-Render", "0"))
                    || !(header("X-External", "1") || header("X-External", "0"))
                {
                    400
                } else if let Err(e) =
                    save_settings(header("X-Render", "1"), header("X-External", "1"))
                {
                    eprintln!("Unable to save settings: {e:#}");
                    500
                } else {
                    204
                };
                let _ = req.respond(Response::empty(status));
                continue;
            }
            if req.url() == "/empty-trash" {
                let status = if !header("X-Confirm", "empty-trash") {
                    403
                } else {
                    let expected = req
                        .headers()
                        .iter()
                        .find(|h| h.field.equiv("X-Trash-Revision"))
                        .map(|h| h.value.as_str())
                        .unwrap_or("");
                    match purge(&mut c, &mut paths, root.as_deref(), expected) {
                        Ok(()) => 204,
                        Err(e) => {
                            eprintln!("Empty Trash stopped: {e:#}");
                            409
                        }
                    }
                };
                let _ = req.respond(Response::empty(status));
                continue;
            }
            let (route, id) = req.url().split_once("?id=").unwrap_or(("", ""));
            let status = match (route, id.parse::<i64>()) {
                ("/trash" | "/restore", Ok(id)) => {
                    match change(&c, &mut paths, root.as_deref(), id, route == "/trash") {
                        Ok(()) => 204,
                        Err(e) => {
                            eprintln!("Move failed: {e:#}");
                            409
                        }
                    }
                }
                _ => 400,
            };
            let _ = req.respond(Response::empty(status));
            continue;
        }
        let result = if req.url().split('?').next() == Some("/settings") {
            let settings = read_settings().unwrap_or_else(|e| {
                eprintln!("Cannot read settings: {e:#}");
                Value::Null
            });
            Ok((
                "application/json",
                serde_json::to_vec(&json!({"settings":settings,"token":token}))?,
                None,
            ))
        } else {
            api(
                &c,
                folder.then_some(&paths),
                req.url(),
                if writable { &token } else { "" },
            )
        };
        let Ok((mime, data, file)) = result else {
            let _ = req.respond(Response::empty(404));
            continue;
        };
        let header = |k: &str, v: &str| Header::from_bytes(k, v).unwrap();
        let mut res=Response::from_data(data).with_header(header("Content-Type",mime)).with_header(header("Cache-Control","no-store")).with_header(header("X-Content-Type-Options","nosniff")).with_header(header("Content-Security-Policy","default-src 'none'; frame-src 'self'; img-src data: https: http:; connect-src 'self'; script-src 'unsafe-inline'; style-src 'unsafe-inline'; frame-ancestors 'none'"));
        if let Some(f) = file {
            res.add_header(header(
                "Content-Disposition",
                &format!("attachment; filename=\"{f}\""),
            ));
        }
        let _ = req.respond(res);
    }
    Ok(())
}
// Never replace an existing file, even when resuming a partial export.
fn write_export(path: &Path, data: &[u8]) -> Result<()> {
    match fs::File::create_new(path) {
        Ok(mut file) => {
            if let Err(err) = file.write_all(data) {
                drop(file);
                let _ = fs::remove_file(path);
                return Err(err.into());
            }
        }
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
            ensure!(
                path.symlink_metadata()?.is_file() && fs::read(path)? == data,
                "Existing file differs. Choose a new export folder"
            );
        }
        Err(e) => return Err(e.into()),
    }
    Ok(())
}

mod pst;

fn open_archive(db: &Path) -> Result<Connection> {
    let c = Connection::open_with_flags(db, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    ensure!(
        c.query_row("pragma application_id", [], |r| r.get::<_, i64>(0))? == 474001,
        "Expected a gmvault-web database"
    );
    if !c.table_exists(None, "deleted")? {
        c.execute_batch("create temp table deleted(id integer primary key)")?;
    }
    Ok(c)
}

fn export(db: &Path, root: &Path) -> Result<()> {
    let c = open_archive(db)?;
    let mut stmt =
        c.prepare("select gm, strftime('%Y-%m',stamp,'unixepoch'),meta,raw from mail where id not in (select id from deleted)")?;
    let mut rows = stmt.query([])?;
    fs::create_dir_all(root)?;
    let mut count = 0;
    let mut months = std::collections::HashSet::new();
    while let Some(row) = rows.next()? {
        let key: String = row.get(0)?;
        ensure!(
            !key.is_empty() && !key.contains(['/', '\\', ':', '\0']),
            "Invalid message filename"
        );
        let month: String = row.get(1).context("Invalid message date")?;
        let dir = root.join(&month);
        if months.insert(month) {
            fs::create_dir_all(&dir)?;
            ensure!(
                dir.symlink_metadata()?.is_dir()
                    && dir.canonicalize()?.parent() == Some(root.canonicalize()?.as_path()),
                "Unsafe month directory"
            );
        }
        let meta: String = row.get(2)?;
        let raw = row.get_ref(3)?.as_blob()?;
        let save = |suffix: &str, data: &[u8]| {
            let path = dir.join(format!("{key}.{suffix}"));
            write_export(&path, data).with_context(|| format!("Cannot export {}", path.display()))
        };
        save("eml.gz", raw)?;
        if meta != "null" {
            save("meta", meta.as_bytes())?;
        }
        count += 1;
        if count % 1000 == 0 {
            println!("{count} messages processed");
        }
    }
    println!(
        "{count} messages exported or verified in {}",
        root.display()
    );
    Ok(())
}

#[cfg(windows)]
fn browse(folder: bool) -> Result<Option<std::path::PathBuf>> {
    // Only the picker runs in PowerShell. The HTTP server stays in this console.
    let picker = if folder {
        r#"
        $dialog = New-Object System.Windows.Forms.FolderBrowserDialog
        $dialog.Description = 'Select a GMVault mail folder'
        $dialog.ShowNewFolderButton = $false
        if ($dialog.ShowDialog() -eq 'OK') { [Console]::Write($dialog.SelectedPath) }
    "#
    } else {
        r#"
        $dialog = New-Object System.Windows.Forms.OpenFileDialog
        $dialog.Title = 'Open a GMVault database'
        $dialog.Filter = 'Mail databases (*.db;*.sqlite;*.sqlite3)|*.db;*.sqlite;*.sqlite3|All files (*.*)|*.*'
        if ($dialog.ShowDialog() -eq 'OK') { [Console]::Write($dialog.FileName) }
    "#
    };
    let script = format!(
        "$ErrorActionPreference='Stop'; [Console]::OutputEncoding=[Text.UTF8Encoding]::new($false); Add-Type -AssemblyName System.Windows.Forms; {picker}"
    );
    let shell =
        std::path::PathBuf::from(env::var_os("SystemRoot").context("Missing Windows directory")?)
            .join(r"System32\WindowsPowerShell\v1.0\powershell.exe");
    let output = Command::new(shell)
        .args(["-NoProfile", "-STA", "-Command", &script])
        .output()?;
    ensure!(
        output.status.success(),
        "File picker unavailable. Enter a path instead."
    );
    let value = String::from_utf8(output.stdout)?;
    Ok((!value.is_empty()).then(|| value.into()))
}

fn interactive() -> Result<()> {
    println!("GMVault Web\nEnter a database or folder path, or drag it into this window.");
    #[cfg(windows)]
    println!("[D] Browse for a database    [F] Browse for a folder");
    let default = env::current_exe()?.with_file_name("mail.db");
    loop {
        if default.is_file() {
            println!("[Enter] Open {}", default.display());
        }
        print!("Archive ([Q] quit): ");
        std::io::stdout().flush()?;
        let mut line = String::new();
        if std::io::stdin().read_line(&mut line)? == 0 {
            return Ok(());
        }
        let input = line.trim().trim_matches('"');
        let path = match input {
            "q" | "Q" => return Ok(()),
            "" if default.is_file() => default.clone(),
            "" => continue,
            #[cfg(windows)]
            "d" | "D" | "f" | "F" => match browse(input.eq_ignore_ascii_case("f")) {
                Ok(Some(path)) => path,
                Ok(None) => continue,
                Err(e) => {
                    eprintln!("{e}");
                    continue;
                }
            },
            _ => std::path::PathBuf::from(input),
        };
        println!("Opening {}", path.display());
        match serve(&path, true) {
            Ok(()) => return Ok(()),
            Err(e) => eprintln!("Could not open the archive: {e:#}"),
        }
    }
}

const HELP: &str = r#"Browse a GMVault backup locally or convert it to a SQLite database.

Usage:
  gmvault-web                                  Choose an archive interactively
  gmvault-web PATH                             Open a database or mail folder
  gmvault-web serve PATH [--no-open]           Start the local browser viewer
  gmvault-web import FOLDER DATABASE           Add mail, skipping existing IDs
  gmvault-web export DATABASE FOLDER           Restore mail to month folders
  gmvault-web export-pst PATH FILE.pst         Export a database or folder to Outlook
  gmvault-web export-pst PATH DIRECTORY --split  Write numbered PST files

Options:
  --no-open       Print the local URL without launching a browser
  --split         Write up to 10 GB per PST in a new directory
  -h, --help      Show this help and exit
  -V, --version   Show the installed version and exit

Examples:
  gmvault-web serve "Demo Mail"
  gmvault-web import "Demo Mail" demo.db
  gmvault-web serve demo.db --no-open
  gmvault-web export demo.db "Restored Mail"
  gmvault-web export-pst demo.db archive.pst
  gmvault-web export-pst "Demo Mail" pst-parts --split

Press Ctrl+C to stop the viewer. Export skips Trash. Empty Trash permanently
deletes the trashed messages from the open archive."#;

fn main() -> Result<()> {
    let a = env::args_os().skip(1).collect::<Vec<_>>();
    if a.iter().any(|arg| arg == "--help" || arg == "-h") {
        println!("GMVault Web {}\n{HELP}", env!("CARGO_PKG_VERSION"));
        return Ok(());
    }
    match a.as_slice() {
        [] => interactive(),
        [flag] if flag == "--version" || flag == "-V" => {
            println!("GMVault Web {}", env!("CARGO_PKG_VERSION"));
            Ok(())
        }
        [cmd] if cmd == "serve" || cmd == "import" || cmd == "export" || cmd == "export-pst" => {
            bail!(
                "Missing arguments for {}. Run gmvault-web --help.",
                cmd.to_string_lossy()
            )
        }
        [cmd, root, db] if cmd == "import" => import(Path::new(root), Path::new(db)),
        [cmd, input, dest] if cmd == "export-pst" => {
            pst::export(Path::new(input), Path::new(dest), false)
        }
        [cmd, input, dest, opt] if cmd == "export-pst" && opt == "--split" => {
            pst::export(Path::new(input), Path::new(dest), true)
        }
        [cmd, db, root] if cmd == "export" => export(Path::new(db), Path::new(root)),
        [cmd, db] if cmd == "serve" => serve(Path::new(db), true),
        [cmd, db, opt] if cmd == "serve" && opt == "--no-open" => serve(Path::new(db), false),
        [db] => serve(Path::new(db), true),
        _ => bail!("Invalid arguments. Run gmvault-web --help."),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn date_ranges_include_start_and_exclude_next_midnight() -> Result<()> {
        let db = Connection::open_in_memory()?;
        db.execute_batch("create table mail(id integer primary key,stamp integer,sender text default '',subject text default '',body text default '',files text default '[]');
        create table deleted(id integer primary key);
        insert into mail(id,stamp) values(1,-1),(2,0),(3,86399),(4,86400);")?;
        let ids = |query: &str| -> Result<Vec<i64>> {
            let (_, data, _) = api(&db, None, &format!("/list?{query}"), "")?;
            let rows: Vec<Value> = serde_json::from_slice(&data)?;
            Ok(rows.iter().map(|row| row["id"].as_i64().unwrap()).collect())
        };
        assert_eq!(ids("since=0&before=86400")?, vec![3, 2]);
        assert_eq!(ids("since=0")?, vec![4, 3, 2]);
        assert_eq!(ids("before=0")?, vec![1]);
        assert_eq!(ids("since=0&before=86400&offset=1")?, vec![2]);
        Ok(())
    }

    #[test]
    fn preview_keeps_text_only_messages_plain() {
        let value = preview(b"Subject: Test\r\nContent-Type: text/plain\r\n\r\nHello").unwrap();
        assert_eq!(value["html"], "");
    }

    #[test]
    fn preview_resolves_related_image() {
        let raw = concat!(
            "MIME-Version: 1.0\r\nContent-Type: multipart/related; boundary=x\r\n\r\n",
            "--x\r\nContent-Type: text/html\r\n\r\n<img src='cid:logo'>\r\n",
            "--x\r\nContent-Type: image/png\r\nContent-ID: <logo>\r\n",
            "Content-Transfer-Encoding: base64\r\n\r\niVBORw==\r\n--x--\r\n"
        );
        let value = preview(raw.as_bytes()).unwrap();
        assert!(value["html"].as_str().unwrap().contains("cid:logo"));
        assert_eq!(
            value["images"]["cid:logo"],
            "data:image/png;base64,iVBORw=="
        );
    }
}
