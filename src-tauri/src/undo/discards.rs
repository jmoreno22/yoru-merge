use std::fs::{self, File};
use std::io;
use std::path::{Component, Path, PathBuf};

use chrono::{DateTime, NaiveDateTime, Utc};
use git2::{ObjectType, Oid};
use serde::Deserialize;
use serde_json::{json, Value};

use crate::commands::git::{git_path, validate_discard_id, validate_pathspec, GitCmd};
use crate::commands::staging::arg_batches;
use crate::models::undo::{
    DiscardOperation, DiscardPreview, DiscardTarget, NotRecoverableFile, NotRecoverableReason,
    SavedDiscardInfo,
};

/// Spec §6: a file above this is not kept.
pub const MAX_FILE_BYTES: u64 = 50 * 1024 * 1024;
/// Spec §6: the most one saved discard keeps in total.
pub const MAX_DISCARD_BYTES: u64 = 500 * 1024 * 1024;

const MANIFEST: &str = "manifest.json";
/// Copies live under `<id>/files/` so no repository path can shadow the manifest.
const COPIES: &str = "files";

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Regular,
    /// A tracked file missing from the working tree: nothing to copy, but the
    /// manifest records it so a restore can delete it again.
    Deleted,
    /// A symlink, directory or other entry whose bytes a copy would not capture.
    NotRegular,
}

/// A working-tree file a discard is about to touch.
struct Candidate {
    /// Lossy repository-relative path with forward slashes: what the manifest and
    /// the messages show.
    rel: String,
    path: PathBuf,
    tracked: bool,
    valid_name: bool,
    kind: Kind,
    size: u64,
    executable: bool,
}

/// `YYYYMMDDTHHMMSSZ-NN`: UTC second plus a per-second counter.
pub fn format_id(now: DateTime<Utc>, counter: u32) -> String {
    format!("{}-{counter:02}", now.format("%Y%m%dT%H%M%SZ"))
}

/// Which files of `target` would not be kept, largest first, by whole-file size.
pub fn preview(worktree: &Path, target: &DiscardTarget) -> Result<DiscardPreview, String> {
    let candidates = candidates(worktree, target)?;
    let mut not_recoverable: Vec<NotRecoverableFile> = candidates
        .iter()
        .zip(verdicts(&candidates))
        .filter_map(|(c, reason)| {
            reason.map(|reason| NotRecoverableFile {
                path: c.rel.clone(),
                size: c.size,
                reason,
            })
        })
        .collect();
    not_recoverable.sort_by(|a, b| b.size.cmp(&a.size).then_with(|| a.path.cmp(&b.path)));
    Ok(DiscardPreview { not_recoverable })
}

/// Writes `<git-dir>/yoru-merge/discards/<id>/` (copies + manifest) via `<id>.partial`
/// and returns the id. On any failure nothing is left behind and the error names the file.
pub fn write_saved_discard(
    worktree: &Path,
    operation: DiscardOperation,
    target: &DiscardTarget,
    now: DateTime<Utc>,
) -> Result<String, String> {
    let candidates = candidates(worktree, target)?;
    let reasons = verdicts(&candidates);
    let store = store_dir(worktree)?;
    fs::create_dir_all(&store).map_err(|e| format!("cannot create the discard store: {e}"))?;

    let id = next_id(&store, now)?;
    let partial = store.join(format!("{id}.partial"));
    let written = stage(&partial, &id, operation, now, &candidates, &reasons)
        .and_then(|()| fs::rename(&partial, store.join(&id)).map_err(|e| e.to_string()));
    if let Err(message) = written {
        let _ = fs::remove_dir_all(&partial);
        return Err(message);
    }
    Ok(id)
}

/// Stamps each kept file's manifest entry with its fingerprint after git ran
/// (`null` when the file is gone).
pub fn record_post_fingerprints(worktree: &Path, id: &str) -> Result<(), String> {
    validate_discard_id(id)?;
    let folder = store_dir(worktree)?.join(id);
    let manifest_path = folder.join(MANIFEST);
    let raw = fs::read(&manifest_path).map_err(|e| format!("cannot read the manifest: {e}"))?;
    let mut manifest: Value =
        serde_json::from_slice(&raw).map_err(|e| format!("corrupt manifest: {e}"))?;

    let files = manifest["files"]
        .as_array_mut()
        .ok_or("corrupt manifest: no file list")?;
    for entry in files.iter_mut().filter(|f| f["kept"] == true) {
        let rel = entry["path"].as_str().ok_or("corrupt manifest: no path")?;
        let path = inside_worktree(worktree, rel)?;
        entry["post_fingerprint"] = match Oid::hash_file(ObjectType::Blob, &path) {
            Ok(oid) => Value::String(oid.to_string()),
            Err(_) if !path.exists() => Value::Null,
            Err(e) => return Err(format!("cannot fingerprint {rel}: {e}")),
        };
    }

    let tmp = folder.join(format!("{MANIFEST}.tmp"));
    let bytes = serde_json::to_vec_pretty(&manifest).map_err(|e| e.to_string())?;
    write_synced(&tmp, &bytes).map_err(|e| format!("cannot write the manifest: {e}"))?;
    fs::rename(&tmp, &manifest_path).map_err(|e| format!("cannot write the manifest: {e}"))
}

/// What `restore` did: wrote every kept file, or refused because some changed since the discard.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RestoreOutcome {
    Restored(Vec<String>),
    Changed(Vec<String>),
}

/// Saved discards, newest first; `file_count` counts the kept files.
pub fn list(worktree: &Path) -> Result<Vec<SavedDiscardInfo>, String> {
    let Some(entries) = read_store(worktree)? else {
        return Ok(Vec::new());
    };
    let mut infos: Vec<SavedDiscardInfo> = entries
        .flatten()
        .filter_map(|entry| {
            let id = entry.file_name().to_string_lossy().into_owned();
            validate_discard_id(&id).ok()?;
            // One unreadable folder must not hide the others.
            let manifest = read_manifest(&entry.path()).ok()?;
            Some(SavedDiscardInfo {
                id,
                created_at: manifest.created_at,
                operation: manifest.operation,
                file_count: manifest.files.iter().filter(|f| f.kept).count() as u32,
            })
        })
        .collect();
    infos.sort_by(|a, b| b.id.cmp(&a.id));
    Ok(infos)
}

/// Unified diff from the working tree to the saved copies, i.e. what a restore would change.
pub fn diff(worktree: &Path, id: &str) -> Result<String, String> {
    const NOTHING: &str = "/dev/null";
    let folder = saved_folder(worktree, id)?;
    let mut text = String::new();
    for entry in read_manifest(&folder)?.files.iter().filter(|f| f.kept) {
        let current = inside_worktree(worktree, &entry.path)?;
        let copy = folder.join(COPIES).join(&entry.path);
        let side = |path: &Path, present: bool| {
            if present && path.is_file() {
                git_path(path)
            } else {
                NOTHING.to_owned()
            }
        };
        let (from, to) = (side(&current, true), side(&copy, !entry.deleted));
        if from == NOTHING && to == NOTHING {
            continue;
        }
        let out = GitCmd::in_repo(&git_path(worktree))
            .args(["diff", "--no-index", "--no-color", "--"])
            .arg(&from)
            .arg(&to)
            .output()?;
        // `--no-index` exits 1 when the sides differ.
        if !matches!(out.status.code(), Some(0 | 1)) {
            return Err(String::from_utf8_lossy(&out.stderr).trim().to_owned());
        }
        let paths: Vec<&str> = [&from, &to]
            .into_iter()
            .map(String::as_str)
            .filter(|p| *p != NOTHING)
            .collect();
        text.push_str(&relative_headers(
            &String::from_utf8_lossy(&out.stdout),
            &paths,
            &entry.path,
        ));
    }
    Ok(text)
}

/// `--no-index` prints the absolute paths it was given in the file headers; swap them for
/// the repository-relative path so the diff reads like a stash diff. Only header lines
/// change: a removed line that happens to start with `-- ` is content, not a header.
/// Git drops a Unix path's leading `/` after the `a/` / `b/` prefix, so that slash is not
/// part of what gets replaced.
fn relative_headers(diff: &str, absolute: &[&str], rel: &str) -> String {
    let mut in_hunk = false;
    let mut out = String::with_capacity(diff.len());
    for line in diff.split_inclusive('\n') {
        if line.starts_with("diff --git ") {
            in_hunk = false;
        } else if line.starts_with("@@") {
            in_hunk = true;
        }
        if in_hunk {
            out.push_str(line);
        } else {
            out.push_str(&absolute.iter().fold(line.to_owned(), |l, a| {
                l.replace(a.trim_start_matches('/'), rel)
            }));
        }
    }
    out
}

/// Writes every kept file back, but only while each still has the content the discard left.
/// A failed write puts the files already written back and returns the error.
pub fn restore(worktree: &Path, id: &str) -> Result<RestoreOutcome, String> {
    let targets = restore_targets(worktree, id)?;
    let changed = changed_targets(&targets);
    if !changed.is_empty() {
        return Ok(RestoreOutcome::Changed(changed));
    }
    write_targets(&targets).map(RestoreOutcome::Restored)
}

/// The kept files that no longer hold what the discard left.
pub(crate) fn changed_since_discard(worktree: &Path, id: &str) -> Result<Vec<String>, String> {
    Ok(changed_targets(&restore_targets(worktree, id)?))
}

/// `restore` without its fingerprint check, for a caller that ran
/// `changed_since_discard` before a step of its own that rewrites those files.
pub(crate) fn write_back(worktree: &Path, id: &str) -> Result<Vec<String>, String> {
    write_targets(&restore_targets(worktree, id)?)
}

type Target = (ManifestFile, PathBuf, PathBuf);

/// Every kept file with its place in the tree and its copy, validated before the first write.
fn restore_targets(worktree: &Path, id: &str) -> Result<Vec<Target>, String> {
    let folder = saved_folder(worktree, id)?;
    let entries = read_manifest(&folder)?.files.into_iter().filter(|f| f.kept);
    let mut targets = Vec::new();
    for entry in entries {
        let path = inside_worktree(worktree, &entry.path)?;
        resolves_inside(worktree, &path)?;
        let copy = folder.join(COPIES).join(&entry.path);
        if !entry.deleted && !copy.is_file() {
            return Err(format!("the saved copy of {} is missing", entry.path));
        }
        targets.push((entry, path, copy));
    }
    Ok(targets)
}

fn changed_targets(targets: &[Target]) -> Vec<String> {
    targets
        .iter()
        .filter(|(entry, path, _)| !still_as_discarded(entry, path))
        .map(|(entry, _, _)| entry.path.clone())
        .collect()
}

fn write_targets(targets: &[Target]) -> Result<Vec<String>, String> {
    let mut undo: Vec<(PathBuf, Backup)> = Vec::new();
    for (entry, path, copy) in targets {
        let step = backup(path).and_then(|previous| {
            undo.push((path.clone(), previous));
            put_back(entry, path, copy).map_err(|e| e.to_string())
        });
        if let Err(message) = step {
            roll_back(&undo);
            return Err(format!("cannot restore {}: {message}", entry.path));
        }
    }
    Ok(targets.iter().map(|(f, _, _)| f.path.clone()).collect())
}

/// After git failed part way: a saved discard whose kept files all still match the
/// tree holds nothing the tree lost and is deleted; otherwise it is stamped so it can
/// be restored, and the returned error points to it.
pub fn settle_failed(worktree: &Path, id: &str, message: String) -> String {
    if untouched(worktree, id).unwrap_or(false) {
        let _ = delete(worktree, id);
        return message;
    }
    // A missing stamp only makes a later restore refuse, never overwrite.
    let _ = record_post_fingerprints(worktree, id);
    format!("{message}\nPart of it was already discarded: a copy is kept in Recent discards.")
}

fn untouched(worktree: &Path, id: &str) -> Result<bool, String> {
    Ok(restore_targets(worktree, id)?
        .iter()
        .all(|(entry, path, copy)| {
            if entry.deleted {
                return !path.exists();
            }
            matches!(
                (Oid::hash_file(ObjectType::Blob, path), Oid::hash_file(ObjectType::Blob, copy)),
                (Ok(now), Ok(kept)) if now == kept
            )
        }))
}

pub fn delete(worktree: &Path, id: &str) -> Result<(), String> {
    let folder = saved_folder(worktree, id)?;
    fs::remove_dir_all(&folder).map_err(|e| format!("cannot delete the saved discard: {e}"))
}

/// Removes saved discards older than seven days at `now`, plus `.partial` leftovers;
/// returns the removed ids.
pub fn expire(worktree: &Path, now: DateTime<Utc>) -> Result<Vec<String>, String> {
    let Some(entries) = read_store(worktree)? else {
        return Ok(Vec::new());
    };
    let mut removed = Vec::new();
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        let leftover = name.ends_with(".partial");
        let expired = validate_discard_id(&name).is_ok() && is_expired(&name, now);
        if !leftover && !expired {
            continue;
        }
        fs::remove_dir_all(entry.path())
            .map_err(|e| format!("cannot remove the saved discard {name}: {e}"))?;
        if !leftover {
            removed.push(name);
        }
    }
    removed.sort();
    Ok(removed)
}

#[derive(Deserialize)]
struct Manifest {
    created_at: String,
    operation: DiscardOperation,
    files: Vec<ManifestFile>,
}

#[derive(Deserialize)]
struct ManifestFile {
    path: String,
    deleted: bool,
    post_fingerprint: Option<String>,
    kept: bool,
}

/// `None` when the store does not exist yet.
fn read_store(worktree: &Path) -> Result<Option<fs::ReadDir>, String> {
    match fs::read_dir(store_dir(worktree)?) {
        Ok(entries) => Ok(Some(entries)),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(format!("cannot read the discard store: {e}")),
    }
}

/// The folder of a saved discard; the id is validated before the filesystem is touched.
fn saved_folder(worktree: &Path, id: &str) -> Result<PathBuf, String> {
    validate_discard_id(id)?;
    let folder = store_dir(worktree)?.join(id);
    if folder.is_dir() {
        Ok(folder)
    } else {
        Err("saved discard not found".into())
    }
}

fn read_manifest(folder: &Path) -> Result<Manifest, String> {
    let raw =
        fs::read(folder.join(MANIFEST)).map_err(|e| format!("cannot read the manifest: {e}"))?;
    serde_json::from_slice(&raw).map_err(|e| format!("corrupt manifest: {e}"))
}

fn is_expired(id: &str, now: DateTime<Utc>) -> bool {
    NaiveDateTime::parse_from_str(&id[..16], "%Y%m%dT%H%M%SZ")
        .is_ok_and(|created| now - created.and_utc() > chrono::Duration::days(7))
}

/// A symlinked parent inside the tree could still lead outside it, so the nearest
/// existing ancestor is resolved and compared with the resolved root.
fn resolves_inside(worktree: &Path, path: &Path) -> Result<(), String> {
    let root = worktree
        .canonicalize()
        .map_err(|e| format!("cannot resolve the working tree: {e}"))?;
    let anchor = path
        .ancestors()
        .find(|a| a.exists())
        .and_then(|a| a.canonicalize().ok());
    match anchor {
        Some(anchor) if anchor.starts_with(&root) => Ok(()),
        _ => Err(format!(
            "{} is not a path inside the repository",
            path.display()
        )),
    }
}

/// Whether the file still holds what the discard left; compared by content, so
/// staging or touching the mtime is not a change.
fn still_as_discarded(entry: &ManifestFile, path: &Path) -> bool {
    match (
        &entry.post_fingerprint,
        Oid::hash_file(ObjectType::Blob, path),
    ) {
        (Some(expected), Ok(actual)) => actual.to_string() == *expected,
        (None, Err(_)) => !path.exists(),
        _ => false,
    }
}

type Backup = Option<(Vec<u8>, fs::Permissions)>;

fn backup(path: &Path) -> Result<Backup, String> {
    match fs::symlink_metadata(path) {
        Ok(meta) if meta.is_file() => {
            let bytes = fs::read(path).map_err(|e| e.to_string())?;
            Ok(Some((bytes, meta.permissions())))
        }
        Ok(_) => Err("it is not a regular file".into()),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e.to_string()),
    }
}

fn put_back(entry: &ManifestFile, path: &Path, copy: &Path) -> io::Result<()> {
    if entry.deleted {
        return match fs::remove_file(path) {
            Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e),
            _ => Ok(()),
        };
    }
    // The copy carries the executable bit where the filesystem has one.
    copy_into(copy, path)
}

/// Best effort, newest first: the original failure is the one worth reporting.
fn roll_back(undo: &[(PathBuf, Backup)]) {
    for (path, previous) in undo.iter().rev() {
        match previous {
            Some((bytes, permissions)) => {
                let _ = write_synced(path, bytes);
                let _ = fs::set_permissions(path, permissions.clone());
            }
            None => {
                let _ = fs::remove_file(path);
            }
        }
    }
}

fn store_dir(worktree: &Path) -> Result<PathBuf, String> {
    let git_dir = GitCmd::in_repo(&git_path(worktree))
        .args(["rev-parse", "--absolute-git-dir"])
        .run()?;
    Ok(Path::new(git_dir.trim())
        .join("yoru-merge")
        .join("discards"))
}

/// A manifest path as a file under the worktree; refuses anything that could leave it.
fn inside_worktree(worktree: &Path, rel: &str) -> Result<PathBuf, String> {
    validate_pathspec(rel)?;
    let relative = Path::new(rel);
    if !relative
        .components()
        .all(|c| matches!(c, Component::Normal(_) | Component::CurDir))
    {
        return Err(format!("{rel} is not a path inside the repository"));
    }
    Ok(worktree.join(relative))
}

fn next_id(store: &Path, now: DateTime<Utc>) -> Result<String, String> {
    let prefix = format_id(now, 0);
    let prefix = &prefix[..prefix.len() - 2];
    let taken = fs::read_dir(store)
        .map_err(|e| format!("cannot read the discard store: {e}"))?
        .flatten()
        .filter_map(|e| {
            let name = e.file_name().to_string_lossy().into_owned();
            name.strip_prefix(prefix)?.get(..2)?.parse::<u32>().ok()
        })
        .max()
        .unwrap_or(0);
    if taken >= 99 {
        return Err("too many saved discards in the same second".into());
    }
    Ok(format_id(now, taken + 1))
}

fn stage(
    partial: &Path,
    id: &str,
    operation: DiscardOperation,
    now: DateTime<Utc>,
    candidates: &[Candidate],
    reasons: &[Option<NotRecoverableReason>],
) -> Result<(), String> {
    fs::create_dir_all(partial).map_err(|e| format!("cannot create the discard folder: {e}"))?;
    let mut entries = Vec::with_capacity(candidates.len());
    for (c, reason) in candidates.iter().zip(reasons) {
        let kept = reason.is_none();
        if kept && c.kind == Kind::Regular {
            copy_into(&c.path, &partial.join(COPIES).join(&c.rel)).map_err(|e| {
                format!(
                    "Nothing discarded: couldn't keep a copy of {} ({e}).",
                    c.rel
                )
            })?;
        }
        entries.push(json!({
            "path": c.rel,
            "tracked": c.tracked,
            "executable": c.executable,
            "size": c.size,
            "deleted": c.kind == Kind::Deleted,
            "post_fingerprint": null,
            "kept": kept,
        }));
    }
    let manifest = json!({
        "version": 1,
        "id": id,
        "created_at": now.format("%Y-%m-%dT%H:%M:%SZ").to_string(),
        "operation": operation,
        "files": entries,
    });
    let bytes = serde_json::to_vec_pretty(&manifest).map_err(|e| e.to_string())?;
    write_synced(&partial.join(MANIFEST), &bytes)
        .map_err(|e| format!("cannot write the manifest: {e}"))
}

/// Byte-for-byte copy, flushed to disk. Done by hand rather than `fs::copy` because
/// flushing needs a writable handle, which a copied read-only attribute would deny.
fn copy_into(src: &Path, dest: &Path) -> io::Result<()> {
    if let Some(parent) = dest.parent() {
        fs::create_dir_all(parent)?;
    }
    let mut from = File::open(src)?;
    let mut to = File::create(dest)?;
    io::copy(&mut from, &mut to)?;
    to.sync_all()?;
    #[cfg(unix)]
    fs::set_permissions(dest, from.metadata()?.permissions())?;
    Ok(())
}

fn write_synced(path: &Path, bytes: &[u8]) -> io::Result<()> {
    use std::io::Write;
    let mut file = File::create(path)?;
    file.write_all(bytes)?;
    file.sync_all()
}

/// Why each candidate is not kept, in candidate order. A file over the per-file
/// limit goes first; then, while the rest exceeds the total, the largest goes.
fn verdicts(candidates: &[Candidate]) -> Vec<Option<NotRecoverableReason>> {
    let mut reasons: Vec<Option<NotRecoverableReason>> = candidates
        .iter()
        .map(|c| {
            if !c.valid_name {
                Some(NotRecoverableReason::UnsupportedName)
            } else if c.kind == Kind::NotRegular {
                Some(NotRecoverableReason::NotRegularFile)
            } else if c.size > MAX_FILE_BYTES {
                Some(NotRecoverableReason::FileTooLarge)
            } else {
                None
            }
        })
        .collect();

    let mut kept: Vec<usize> = (0..candidates.len())
        .filter(|&i| reasons[i].is_none())
        .collect();
    kept.sort_by_key(|&i| candidates[i].size);
    let mut total: u64 = kept.iter().map(|&i| candidates[i].size).sum();
    while total > MAX_DISCARD_BYTES {
        let Some(largest) = kept.pop() else { break };
        total -= candidates[largest].size;
        reasons[largest] = Some(NotRecoverableReason::DiscardTooLarge);
    }
    reasons
}

/// The regular files `target` names that exist in the working tree right now.
fn candidates(worktree: &Path, target: &DiscardTarget) -> Result<Vec<Candidate>, String> {
    let repo = git_path(worktree);
    let named: Vec<(String, PathBuf, bool, bool)> = match target {
        DiscardTarget::Files { files } => {
            for file in files {
                inside_worktree(worktree, file)?;
            }
            let tracked = tracked_among(&repo, files)?;
            files
                .iter()
                .map(|f| (f.clone(), PathBuf::from(f), true, tracked.contains(f)))
                .collect()
        }
        DiscardTarget::TrackedChanges => {
            let out = GitCmd::in_repo(&repo)
                .args(["diff", "--name-only", "-z", "HEAD", "--"])
                .output()?;
            if !out.status.success() {
                return Err(String::from_utf8_lossy(&out.stderr).trim().to_owned());
            }
            out.stdout
                .split(|&b| b == 0)
                .filter(|name| !name.is_empty())
                .map(|name| {
                    let (lossy, path, valid) = decode_name(name);
                    (lossy, path, valid, true)
                })
                .collect()
        }
    };

    let mut found = Vec::new();
    for (rel, relative, valid_name, tracked) in named {
        let path = worktree.join(relative);
        let meta = match fs::symlink_metadata(&path) {
            Ok(meta) => meta,
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                if tracked {
                    found.push(Candidate {
                        rel,
                        path,
                        tracked,
                        valid_name,
                        kind: Kind::Deleted,
                        size: 0,
                        executable: false,
                    });
                }
                continue;
            }
            Err(e) => return Err(format!("cannot read {rel}: {e}")),
        };
        let regular = meta.is_file();
        found.push(Candidate {
            rel,
            path,
            tracked,
            valid_name,
            kind: if regular {
                Kind::Regular
            } else {
                Kind::NotRegular
            },
            size: meta.len(),
            executable: regular && is_executable(&meta),
        });
    }
    Ok(found)
}

fn tracked_among(
    repo: &str,
    files: &[String],
) -> Result<std::collections::HashSet<String>, String> {
    let mut tracked = std::collections::HashSet::new();
    for batch in arg_batches(files) {
        let out = GitCmd::in_repo(repo)
            .args(["--literal-pathspecs", "ls-files", "-z", "--"])
            .args(batch)
            .run()?;
        tracked.extend(
            out.split('\0')
                .filter(|name| !name.is_empty())
                .map(str::to_owned),
        );
    }
    Ok(tracked)
}

/// Lossy name, the exact path, and whether the name was valid UTF-8.
fn decode_name(raw: &[u8]) -> (String, PathBuf, bool) {
    match std::str::from_utf8(raw) {
        Ok(name) => (name.to_owned(), PathBuf::from(name), true),
        Err(_) => (
            String::from_utf8_lossy(raw).into_owned(),
            raw_path(raw),
            false,
        ),
    }
}

#[cfg(unix)]
fn raw_path(raw: &[u8]) -> PathBuf {
    use std::os::unix::ffi::OsStrExt;
    PathBuf::from(std::ffi::OsStr::from_bytes(raw))
}

#[cfg(not(unix))]
fn raw_path(raw: &[u8]) -> PathBuf {
    PathBuf::from(String::from_utf8_lossy(raw).into_owned())
}

#[cfg(unix)]
fn is_executable(meta: &fs::Metadata) -> bool {
    use std::os::unix::fs::PermissionsExt;
    meta.permissions().mode() & 0o111 != 0
}

#[cfg(not(unix))]
fn is_executable(_meta: &fs::Metadata) -> bool {
    false
}

#[cfg(test)]
mod tests {
    use std::fs::{self, File};
    use std::path::PathBuf;

    use chrono::TimeZone;
    use serde_json::Value;

    use super::*;
    use crate::commands::git::test_support::{git_ok, init_empty_repo, init_repo, write_file};
    use crate::models::undo::NotRecoverableReason;

    const MB: u64 = 1024 * 1024;

    fn noon() -> DateTime<Utc> {
        Utc.with_ymd_and_hms(2026, 12, 4, 10, 15, 30).unwrap()
    }

    fn files(names: &[&str]) -> DiscardTarget {
        DiscardTarget::Files {
            files: names.iter().map(|n| (*n).to_owned()).collect(),
        }
    }

    fn store(repo: &str) -> PathBuf {
        Path::new(repo).join(".git/yoru-merge/discards")
    }

    fn manifest(repo: &str, id: &str) -> Value {
        let raw = fs::read(store(repo).join(id).join("manifest.json")).expect("manifest");
        serde_json::from_slice(&raw).expect("manifest json")
    }

    fn sparse(repo: &str, name: &str, len: u64) {
        File::create(Path::new(repo).join(name))
            .and_then(|f| f.set_len(len))
            .expect("sparse file");
    }

    /// Keeps `path` unreadable for as long as the returned guard lives.
    #[cfg(windows)]
    fn lock_against_reading(path: &Path) -> impl Sized {
        use std::os::windows::fs::OpenOptionsExt;
        fs::OpenOptions::new()
            .read(true)
            .share_mode(0)
            .open(path)
            .expect("lock file")
    }

    #[cfg(unix)]
    fn lock_against_reading(path: &Path) -> impl Sized {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(path, fs::Permissions::from_mode(0o000)).expect("chmod");
    }

    #[test]
    fn the_id_is_the_utc_second_plus_a_two_digit_counter() {
        assert_eq!(format_id(noon(), 1), "20261204T101530Z-01");
        assert_eq!(format_id(noon(), 12), "20261204T101530Z-12");
    }

    #[test]
    fn a_complete_folder_and_manifest_exist_before_anything_is_discarded() {
        let (_dir, repo) = init_repo();
        write_file(&repo, "a.txt", "line one\r\nline two\r\n");
        let before = fs::read(Path::new(&repo).join("a.txt")).unwrap();

        let id = write_saved_discard(
            Path::new(&repo),
            DiscardOperation::DiscardFile,
            &files(&["a.txt"]),
            noon(),
        )
        .expect("write");

        assert_eq!(id, "20261204T101530Z-01");
        let folder = store(&repo).join(&id);
        assert_eq!(
            fs::read(folder.join("files/a.txt")).unwrap(),
            before,
            "raw bytes"
        );
        assert!(!store(&repo).join(format!("{id}.partial")).exists());
        assert_eq!(fs::read(Path::new(&repo).join("a.txt")).unwrap(), before);

        let m = manifest(&repo, &id);
        assert_eq!(m["id"], id.as_str());
        assert_eq!(m["operation"], "discard_file");
        assert_eq!(m["created_at"], "2026-12-04T10:15:30Z");
        let entry = &m["files"][0];
        assert_eq!(entry["path"], "a.txt");
        assert_eq!(entry["tracked"], true);
        assert_eq!(entry["kept"], true);
        assert_eq!(entry["size"], before.len() as u64);
    }

    #[test]
    fn an_untracked_file_is_copied_and_marked_untracked() {
        let (_dir, repo) = init_repo();
        write_file(&repo, "dir/new.txt", "fresh\n");

        let id = write_saved_discard(
            Path::new(&repo),
            DiscardOperation::DiscardFile,
            &files(&["dir/new.txt"]),
            noon(),
        )
        .expect("write");

        assert_eq!(
            fs::read(store(&repo).join(&id).join("files/dir/new.txt")).unwrap(),
            b"fresh\n"
        );
        assert_eq!(manifest(&repo, &id)["files"][0]["tracked"], false);
    }

    #[test]
    fn two_discards_in_the_same_second_get_distinct_ids() {
        let (_dir, repo) = init_repo();
        write_file(&repo, "a.txt", "v2\n");
        let target = files(&["a.txt"]);
        let op = DiscardOperation::DiscardFile;

        let first = write_saved_discard(Path::new(&repo), op, &target, noon()).unwrap();
        let second = write_saved_discard(Path::new(&repo), op, &target, noon()).unwrap();

        assert_eq!(first, "20261204T101530Z-01");
        assert_eq!(second, "20261204T101530Z-02");
    }

    #[cfg(unix)]
    #[test]
    fn the_executable_bit_is_recorded_and_kept_on_the_copy() {
        use std::os::unix::fs::PermissionsExt;
        let (_dir, repo) = init_repo();
        write_file(&repo, "run.sh", "#!/bin/sh\n");
        let path = Path::new(&repo).join("run.sh");
        fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();

        let id = write_saved_discard(
            Path::new(&repo),
            DiscardOperation::DiscardFile,
            &files(&["run.sh"]),
            noon(),
        )
        .unwrap();

        assert_eq!(manifest(&repo, &id)["files"][0]["executable"], true);
        let mode = fs::metadata(store(&repo).join(&id).join("files/run.sh"))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o111, 0o111);
    }

    #[test]
    fn a_copy_failure_names_the_file_and_leaves_no_folder_and_the_tree_untouched() {
        let (_dir, repo) = init_repo();
        write_file(&repo, "ok.txt", "fine\n");
        write_file(&repo, "locked.txt", "cannot be read\n");
        let _guard = lock_against_reading(&Path::new(&repo).join("locked.txt"));

        let err = write_saved_discard(
            Path::new(&repo),
            DiscardOperation::DiscardAll,
            &files(&["ok.txt", "locked.txt"]),
            noon(),
        )
        .expect_err("a file that cannot be copied must fail the whole write");

        assert!(
            err.contains("locked.txt"),
            "error must name the file: {err}"
        );
        let leftovers: Vec<_> = fs::read_dir(store(&repo))
            .map(|d| d.flatten().map(|e| e.file_name()).collect())
            .unwrap_or_default();
        assert!(leftovers.is_empty(), "left behind: {leftovers:?}");
        assert_eq!(
            fs::read(Path::new(&repo).join("ok.txt")).unwrap(),
            b"fine\n"
        );
    }

    #[test]
    fn a_file_over_fifty_megabytes_is_listed_not_kept_and_has_no_copy() {
        let (_dir, repo) = init_repo();
        write_file(&repo, "small.txt", "tiny\n");
        sparse(&repo, "video.bin", MAX_FILE_BYTES + 1);

        let preview = preview(Path::new(&repo), &files(&["small.txt", "video.bin"])).unwrap();
        assert_eq!(preview.not_recoverable.len(), 1);
        let hit = &preview.not_recoverable[0];
        assert_eq!(hit.path, "video.bin");
        assert_eq!(hit.size, MAX_FILE_BYTES + 1);
        assert_eq!(hit.reason, NotRecoverableReason::FileTooLarge);

        let id = write_saved_discard(
            Path::new(&repo),
            DiscardOperation::DiscardAll,
            &files(&["small.txt", "video.bin"]),
            noon(),
        )
        .unwrap();
        assert!(store(&repo).join(&id).join("files/small.txt").exists());
        assert!(!store(&repo).join(&id).join("files/video.bin").exists());
        let m = manifest(&repo, &id);
        let kept = |name: &str| {
            m["files"]
                .as_array()
                .unwrap()
                .iter()
                .find(|f| f["path"] == name)
                .map(|f| f["kept"].clone())
        };
        assert_eq!(kept("small.txt"), Some(Value::Bool(true)));
        assert_eq!(kept("video.bin"), Some(Value::Bool(false)));
    }

    #[test]
    fn a_file_of_exactly_fifty_megabytes_is_still_kept() {
        let (_dir, repo) = init_repo();
        sparse(&repo, "edge.bin", MAX_FILE_BYTES);

        let preview = preview(Path::new(&repo), &files(&["edge.bin"])).unwrap();

        assert!(preview.not_recoverable.is_empty());
    }

    #[test]
    fn files_beyond_the_five_hundred_megabyte_total_are_named_largest_first() {
        let (_dir, repo) = init_repo();
        // 10 x 40 + 45 + 48 = 493 MB fit; 49 and 50 push past 500 MB; 51 is over the file limit.
        let mut names: Vec<String> = (0..10).map(|n| format!("fit-{n}.bin")).collect();
        for name in &names {
            sparse(&repo, name, 40 * MB);
        }
        for (name, mb) in [
            ("fit-a.bin", 45),
            ("fit-b.bin", 48),
            ("over-c.bin", 49),
            ("over-d.bin", 50),
            ("huge-e.bin", 51),
        ] {
            sparse(&repo, name, mb * MB);
            names.push(name.to_owned());
        }
        let refs: Vec<&str> = names.iter().map(String::as_str).collect();

        let preview = preview(Path::new(&repo), &files(&refs)).unwrap();

        let got: Vec<_> = preview
            .not_recoverable
            .iter()
            .map(|f| (f.path.as_str(), f.size / MB, f.reason))
            .collect();
        assert_eq!(
            got,
            [
                ("huge-e.bin", 51, NotRecoverableReason::FileTooLarge),
                ("over-d.bin", 50, NotRecoverableReason::DiscardTooLarge),
                ("over-c.bin", 49, NotRecoverableReason::DiscardTooLarge),
            ]
        );
    }

    #[test]
    fn a_hunk_sized_change_to_a_big_tracked_file_reports_the_whole_file_size() {
        let (_dir, repo) = init_empty_repo();
        sparse(&repo, "big.dat", MAX_FILE_BYTES + MB);
        git_ok(&repo, &["add", "."]);
        git_ok(&repo, &["commit", "-m", "big"]);
        let mut bytes = fs::read(Path::new(&repo).join("big.dat")).unwrap();
        bytes[0] = 1;
        fs::write(Path::new(&repo).join("big.dat"), bytes).unwrap();

        let preview = preview(Path::new(&repo), &files(&["big.dat"])).unwrap();

        assert_eq!(preview.not_recoverable.len(), 1);
        assert_eq!(preview.not_recoverable[0].size, MAX_FILE_BYTES + MB);
        assert_eq!(
            preview.not_recoverable[0].reason,
            NotRecoverableReason::FileTooLarge
        );
    }

    #[test]
    fn tracked_changes_preview_covers_modified_tracked_files_only() {
        let (_dir, repo) = init_repo();
        write_file(&repo, "a.txt", "v2\n");
        sparse(&repo, "untracked.bin", MAX_FILE_BYTES + 1);

        let preview = preview(Path::new(&repo), &DiscardTarget::TrackedChanges).unwrap();

        assert!(preview.not_recoverable.is_empty());
    }

    #[cfg(unix)]
    #[test]
    fn a_non_utf8_file_name_is_reported_as_not_recoverable() {
        use std::ffi::OsStr;
        use std::os::unix::ffi::OsStrExt;
        let (_dir, repo) = init_empty_repo();
        let odd = Path::new(&repo).join(OsStr::from_bytes(b"caf\xe9.txt"));
        fs::write(&odd, "v1\n").unwrap();
        git_ok(&repo, &["add", "."]);
        git_ok(&repo, &["commit", "-m", "odd"]);
        fs::write(&odd, "v2\n").unwrap();

        let preview = preview(Path::new(&repo), &DiscardTarget::TrackedChanges).unwrap();

        assert_eq!(preview.not_recoverable.len(), 1);
        assert!(preview.not_recoverable[0].path.contains("caf"));
        assert_eq!(preview.not_recoverable[0].size, 3);
    }

    #[test]
    fn a_root_manifest_json_is_kept_like_any_other_file() {
        let (_dir, repo) = init_repo();
        write_file(&repo, "manifest.json", "{\"name\":\"app\"}\n");

        let id = write_saved_discard(
            Path::new(&repo),
            DiscardOperation::DiscardFile,
            &files(&["manifest.json"]),
            noon(),
        )
        .unwrap();

        assert_eq!(
            fs::read(store(&repo).join(&id).join("files/manifest.json")).unwrap(),
            b"{\"name\":\"app\"}\n"
        );
        let m = manifest(&repo, &id);
        assert_eq!(m["id"], id.as_str());
        assert_eq!(m["files"][0]["path"], "manifest.json");
        assert_eq!(m["files"][0]["kept"], true);
    }

    #[test]
    fn a_tracked_file_deleted_in_the_tree_is_recorded_without_a_copy() {
        let (_dir, repo) = init_repo();
        fs::remove_file(Path::new(&repo).join("a.txt")).unwrap();

        let target = files(&["a.txt"]);
        assert!(preview(Path::new(&repo), &target)
            .unwrap()
            .not_recoverable
            .is_empty());
        let id = write_saved_discard(
            Path::new(&repo),
            DiscardOperation::DiscardFile,
            &target,
            noon(),
        )
        .unwrap();
        git_ok(&repo, &["checkout", "--", "a.txt"]);
        record_post_fingerprints(Path::new(&repo), &id).unwrap();

        assert!(!store(&repo).join(&id).join("files/a.txt").exists());
        let entry = &manifest(&repo, &id)["files"][0];
        assert_eq!(entry["path"], "a.txt");
        assert_eq!(entry["tracked"], true);
        assert_eq!(entry["deleted"], true);
        assert_eq!(entry["kept"], true);
        let expected = git_ok(&repo, &["hash-object", "--no-filters", "a.txt"]);
        assert_eq!(entry["post_fingerprint"], expected.as_str());
    }

    /// A build can leave more dirty paths than one Windows command line holds (~32 000 characters).
    #[test]
    fn a_path_list_longer_than_a_command_line_is_previewed_and_kept() {
        let (_dir, repo) = init_repo();
        write_file(&repo, "a.txt", "edited\n");
        let mut names: Vec<String> = (0..1000)
            .map(|n| format!("build/output/generated-artifact-{n:04}.txt"))
            .collect();
        for name in &names {
            write_file(&repo, name, "built\n");
        }
        names.push("a.txt".into());
        assert!(names.iter().map(|n| n.len() + 1).sum::<usize>() > 32 * 1024);
        let target = DiscardTarget::Files { files: names };

        assert!(preview(Path::new(&repo), &target)
            .unwrap()
            .not_recoverable
            .is_empty());
        let id = write_saved_discard(
            Path::new(&repo),
            DiscardOperation::DiscardAll,
            &target,
            noon(),
        )
        .unwrap();

        let m = manifest(&repo, &id);
        let kept = m["files"].as_array().unwrap();
        assert_eq!(kept.len(), 1001);
        let a = kept.iter().find(|f| f["path"] == "a.txt").unwrap();
        assert_eq!(a["tracked"], true);
        assert_eq!(kept.iter().filter(|f| f["tracked"] == true).count(), 1);
    }

    #[test]
    fn a_missing_untracked_file_is_not_recorded() {
        let (_dir, repo) = init_repo();

        let id = write_saved_discard(
            Path::new(&repo),
            DiscardOperation::DiscardFile,
            &files(&["never-existed.txt"]),
            noon(),
        )
        .unwrap();

        assert!(manifest(&repo, &id)["files"].as_array().unwrap().is_empty());
    }

    #[test]
    fn a_directory_is_reported_as_not_a_regular_file() {
        let (_dir, repo) = init_repo();
        write_file(&repo, "dir/inner.txt", "x\n");

        let preview = preview(Path::new(&repo), &files(&["dir"])).unwrap();

        assert_eq!(preview.not_recoverable.len(), 1);
        assert_eq!(preview.not_recoverable[0].path, "dir");
        assert_eq!(
            preview.not_recoverable[0].reason,
            NotRecoverableReason::NotRegularFile
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_symlink_is_reported_as_not_a_regular_file_and_has_no_copy() {
        let (_dir, repo) = init_repo();
        std::os::unix::fs::symlink("a.txt", Path::new(&repo).join("link")).unwrap();
        let target = files(&["link"]);

        let preview = preview(Path::new(&repo), &target).unwrap();
        assert_eq!(preview.not_recoverable.len(), 1);
        assert_eq!(preview.not_recoverable[0].path, "link");
        assert_eq!(
            preview.not_recoverable[0].reason,
            NotRecoverableReason::NotRegularFile
        );

        let id = write_saved_discard(
            Path::new(&repo),
            DiscardOperation::DiscardFile,
            &target,
            noon(),
        )
        .unwrap();
        assert!(!store(&repo).join(&id).join("files/link").exists());
        assert_eq!(manifest(&repo, &id)["files"][0]["kept"], false);
    }

    #[test]
    fn post_fingerprints_hash_the_current_file_and_are_null_for_a_removed_one() {
        let (_dir, repo) = init_repo();
        write_file(&repo, "a.txt", "v2\n");
        write_file(&repo, "gone.txt", "bye\n");
        let id = write_saved_discard(
            Path::new(&repo),
            DiscardOperation::DiscardAll,
            &files(&["a.txt", "gone.txt"]),
            noon(),
        )
        .unwrap();
        git_ok(&repo, &["checkout", "--", "a.txt"]);
        fs::remove_file(Path::new(&repo).join("gone.txt")).unwrap();

        record_post_fingerprints(Path::new(&repo), &id).unwrap();

        let m = manifest(&repo, &id);
        let field = |name: &str| {
            m["files"]
                .as_array()
                .unwrap()
                .iter()
                .find(|f| f["path"] == name)
                .map(|f| f["post_fingerprint"].clone())
        };
        let expected = git_ok(&repo, &["hash-object", "--no-filters", "a.txt"]);
        assert_eq!(field("a.txt"), Some(Value::String(expected)));
        assert_eq!(field("gone.txt"), Some(Value::Null));
    }

    /// Saves `names`, then reverts each the way a discard would: checkout when tracked,
    /// removal when not. Returns the id with post-discard fingerprints recorded.
    fn discard(repo: &str, names: &[&str], now: DateTime<Utc>) -> String {
        let id = write_saved_discard(
            Path::new(repo),
            DiscardOperation::DiscardAll,
            &files(names),
            now,
        )
        .expect("write");
        for name in names {
            if git_ok(repo, &["ls-files", "--", name]).is_empty() {
                let _ = fs::remove_file(Path::new(repo).join(name));
            } else {
                git_ok(repo, &["checkout", "--", name]);
            }
        }
        record_post_fingerprints(Path::new(repo), &id).expect("fingerprints");
        id
    }

    fn read(repo: &str, name: &str) -> Vec<u8> {
        fs::read(Path::new(repo).join(name)).expect("read")
    }

    fn rewrite_manifest(repo: &str, id: &str, edit: impl FnOnce(&mut Value)) {
        let mut m = manifest(repo, id);
        edit(&mut m);
        fs::write(
            store(repo).join(id).join("manifest.json"),
            serde_json::to_vec(&m).unwrap(),
        )
        .unwrap();
    }

    fn store_entries(repo: &str) -> Vec<String> {
        fs::read_dir(store(repo))
            .map(|d| {
                d.flatten()
                    .map(|e| e.file_name().to_string_lossy().into_owned())
                    .collect()
            })
            .unwrap_or_default()
    }

    const BINARY: &[u8] = &[0, 159, 146, 150, 255, 0, 13, 10, 1];

    #[test]
    fn restore_writes_back_the_exact_bytes_crlf_and_binary_included() {
        let (_dir, repo) = init_empty_repo();
        fs::write(Path::new(&repo).join("bin.dat"), [1u8]).unwrap();
        git_ok(&repo, &["add", "."]);
        git_ok(&repo, &["commit", "-m", "bin"]);
        fs::write(Path::new(&repo).join("bin.dat"), BINARY).unwrap();
        fs::write(Path::new(&repo).join("dos.txt"), b"one\r\ntwo\r\n").unwrap();
        let id = discard(&repo, &["bin.dat", "dos.txt"], noon());
        assert_eq!(read(&repo, "bin.dat"), [1u8]);
        assert!(!Path::new(&repo).join("dos.txt").exists());

        let outcome = restore(Path::new(&repo), &id).expect("restore");

        assert_eq!(
            outcome,
            RestoreOutcome::Restored(vec!["bin.dat".into(), "dos.txt".into()])
        );
        assert_eq!(read(&repo, "bin.dat"), BINARY);
        assert_eq!(read(&repo, "dos.txt"), b"one\r\ntwo\r\n");
    }

    #[cfg(unix)]
    #[test]
    fn restore_brings_back_the_executable_bit() {
        use std::os::unix::fs::PermissionsExt;
        let (_dir, repo) = init_repo();
        write_file(&repo, "run.sh", "#!/bin/sh\n");
        let path = Path::new(&repo).join("run.sh");
        fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
        let id = discard(&repo, &["run.sh"], noon());

        restore(Path::new(&repo), &id).expect("restore");

        assert_eq!(
            fs::metadata(&path).unwrap().permissions().mode() & 0o111,
            0o111
        );
    }

    #[test]
    fn a_deleted_entry_is_deleted_again_on_restore() {
        let (_dir, repo) = init_repo();
        fs::remove_file(Path::new(&repo).join("a.txt")).unwrap();
        let id = discard(&repo, &["a.txt"], noon());
        assert_eq!(read(&repo, "a.txt"), b"v1\n");

        let outcome = restore(Path::new(&repo), &id).expect("restore");

        assert_eq!(outcome, RestoreOutcome::Restored(vec!["a.txt".into()]));
        assert!(!Path::new(&repo).join("a.txt").exists());
    }

    #[test]
    fn one_changed_file_restores_nothing_and_names_the_changed_paths() {
        let (_dir, repo) = init_repo();
        write_file(&repo, "a.txt", "v2\n");
        write_file(&repo, "b.txt", "fresh\n");
        let id = discard(&repo, &["a.txt", "b.txt"], noon());
        write_file(&repo, "a.txt", "edited after the discard\n");

        let outcome = restore(Path::new(&repo), &id).expect("a refusal is not an error");

        assert_eq!(outcome, RestoreOutcome::Changed(vec!["a.txt".into()]));
        assert_eq!(read(&repo, "a.txt"), b"edited after the discard\n");
        assert!(!Path::new(&repo).join("b.txt").exists());
        assert!(store(&repo).join(&id).exists(), "the saved discard stays");
    }

    #[test]
    fn a_file_recreated_after_the_discard_counts_as_changed() {
        let (_dir, repo) = init_repo();
        write_file(&repo, "b.txt", "fresh\n");
        let id = discard(&repo, &["b.txt"], noon());
        write_file(&repo, "b.txt", "something else\n");

        let outcome = restore(Path::new(&repo), &id).expect("restore");

        assert_eq!(outcome, RestoreOutcome::Changed(vec!["b.txt".into()]));
    }

    #[test]
    fn staging_or_touching_the_mtime_is_not_a_change() {
        let (_dir, repo) = init_repo();
        write_file(&repo, "a.txt", "v2\n");
        let id = discard(&repo, &["a.txt"], noon());
        git_ok(&repo, &["add", "a.txt"]);
        let later = std::time::SystemTime::now() + std::time::Duration::from_secs(3600);
        File::options()
            .write(true)
            .open(Path::new(&repo).join("a.txt"))
            .and_then(|f| f.set_modified(later))
            .expect("touch");

        let outcome = restore(Path::new(&repo), &id).expect("restore");

        assert_eq!(outcome, RestoreOutcome::Restored(vec!["a.txt".into()]));
        assert_eq!(read(&repo, "a.txt"), b"v2\n");
    }

    #[test]
    fn a_manifest_path_leaving_the_tree_is_rejected_before_any_write() {
        let (_dir, outside) = init_empty_repo();
        let absolute = format!("{}/escaped.txt", outside.replace('\\', "/"));
        for bad in ["../escaped.txt".to_owned(), absolute] {
            let (_dir, repo) = init_repo();
            write_file(&repo, "a.txt", "v2\n");
            let id = discard(&repo, &["a.txt"], noon());
            rewrite_manifest(&repo, &id, |m| {
                let mut escaping = m["files"][0].clone();
                escaping["path"] = Value::String(bad.clone());
                escaping["post_fingerprint"] = Value::Null;
                m["files"].as_array_mut().unwrap().push(escaping);
            });
            let escaped = Path::new(&repo).join("../escaped.txt");

            let result = restore(Path::new(&repo), &id);

            assert!(result.is_err(), "{bad} must be rejected, got {result:?}");
            assert_eq!(
                read(&repo, "a.txt"),
                b"v1\n",
                "nothing may be written first"
            );
            assert!(!escaped.exists());
            assert!(!Path::new(&outside).join("escaped.txt").exists());
        }
    }

    #[test]
    fn a_failed_write_puts_the_files_already_written_back() {
        let (_dir, repo) = init_repo();
        write_file(&repo, "a.txt", "v2\n");
        write_file(&repo, "dir/b.txt", "fresh\n");
        let id = discard(&repo, &["a.txt", "dir/b.txt"], noon());
        // A plain file where the folder of the second copy belongs makes that write fail
        // after a.txt was already written.
        let blocker = Path::new(&repo).join("dir");
        let _ = fs::remove_dir(&blocker);
        fs::write(&blocker, "in the way\n").unwrap();

        let result = restore(Path::new(&repo), &id);

        assert!(result.is_err(), "expected a write failure, got {result:?}");
        assert_eq!(
            read(&repo, "a.txt"),
            b"v1\n",
            "a.txt back to its post-discard content"
        );
        assert_eq!(read(&repo, "dir"), b"in the way\n");
    }

    #[test]
    fn list_is_newest_first_and_counts_the_kept_files() {
        let (_dir, repo) = init_repo();
        write_file(&repo, "a.txt", "v2\n");
        let older = discard(&repo, &["a.txt"], noon());
        write_file(&repo, "x.txt", "x\n");
        write_file(&repo, "y.txt", "y\n");
        sparse(&repo, "huge.bin", MAX_FILE_BYTES + 1);
        let later = noon() + chrono::Duration::minutes(5);
        let newer = write_saved_discard(
            Path::new(&repo),
            DiscardOperation::DiscardFile,
            &files(&["x.txt", "y.txt", "huge.bin"]),
            later,
        )
        .unwrap();

        let listed = list(Path::new(&repo)).expect("list");

        let got: Vec<_> = listed
            .iter()
            .map(|i| (i.id.as_str(), i.file_count))
            .collect();
        assert_eq!(got, [(newer.as_str(), 2), (older.as_str(), 1)]);
        assert_eq!(listed[0].created_at, "2026-12-04T10:20:30Z");
        assert_eq!(listed[0].operation, DiscardOperation::DiscardFile);
    }

    #[test]
    fn list_ignores_partial_leftovers_and_an_empty_store_is_empty() {
        let (_dir, repo) = init_repo();
        assert!(list(Path::new(&repo)).expect("no store yet").is_empty());
        fs::create_dir_all(store(&repo).join("20261204T101530Z-01.partial/files")).unwrap();

        assert!(list(Path::new(&repo)).expect("list").is_empty());
    }

    #[test]
    fn diff_shows_what_a_restore_would_change() {
        let (_dir, repo) = init_repo();
        write_file(&repo, "a.txt", "v2\n");
        let id = discard(&repo, &["a.txt"], noon());

        let text = diff(Path::new(&repo), &id).expect("diff");

        assert!(text.contains("a.txt"), "{text}");
        assert!(text.contains("-v1"), "{text}");
        assert!(text.contains("+v2"), "{text}");
        assert_relative_headers(&text, &repo, "a.txt");
        assert!(text.contains("--- a/a.txt"), "{text}");
        assert!(text.contains("+++ b/a.txt"), "{text}");
    }

    fn assert_relative_headers(text: &str, repo: &str, rel: &str) {
        let header = format!("diff --git a/{rel} b/{rel}");
        assert!(text.contains(&header), "{text}");
        for leaked in [repo, &repo.replace('\\', "/"), "yoru-merge/discards"] {
            assert!(!text.contains(leaked), "{leaked} leaked: {text}");
        }
    }

    #[test]
    fn relative_headers_keep_the_prefix_slash_for_a_unix_absolute_path() {
        let diff = "diff --git a/tmp/r/a.txt b/tmp/r/c/a.txt\n\
                    --- a/tmp/r/a.txt\n\
                    +++ b/tmp/r/c/a.txt\n\
                    @@ -1 +1 @@\n\
                    -v1\n\
                    +v2\n";

        let text = relative_headers(diff, &["/tmp/r/a.txt", "/tmp/r/c/a.txt"], "a.txt");

        assert!(text.starts_with("diff --git a/a.txt b/a.txt\n"), "{text}");
        assert!(text.contains("--- a/a.txt\n+++ b/a.txt\n"), "{text}");
    }

    #[test]
    fn diff_of_a_removed_file_shows_its_whole_content_as_added() {
        let (_dir, repo) = init_repo();
        write_file(&repo, "b.txt", "fresh\n");
        let id = discard(&repo, &["b.txt"], noon());

        let text = diff(Path::new(&repo), &id).expect("diff");

        assert!(text.contains("+fresh"), "{text}");
        assert_relative_headers(&text, &repo, "b.txt");
        assert!(text.contains("--- /dev/null"), "{text}");
        assert!(text.contains("+++ b/b.txt"), "{text}");
    }

    #[test]
    fn delete_leaves_nothing_of_that_id_under_the_store() {
        let (_dir, repo) = init_repo();
        write_file(&repo, "dir/b.txt", "secret\n");
        let doomed = discard(&repo, &["dir/b.txt"], noon());
        write_file(&repo, "c.txt", "keep me\n");
        let kept = discard(&repo, &["c.txt"], noon() + chrono::Duration::seconds(1));

        delete(Path::new(&repo), &doomed).expect("delete");

        assert_eq!(store_entries(&repo), [kept]);
        assert_eq!(list(Path::new(&repo)).unwrap().len(), 1);
    }

    #[test]
    fn unknown_or_malformed_ids_are_errors() {
        let (_dir, repo) = init_repo();
        let wt = Path::new(&repo);
        for id in ["20261204T101530Z-09", "../outside", ""] {
            assert!(diff(wt, id).is_err(), "diff {id}");
            assert!(restore(wt, id).is_err(), "restore {id}");
            assert!(delete(wt, id).is_err(), "delete {id}");
        }
    }

    #[test]
    fn expiry_removes_after_seven_days_and_keeps_just_inside_the_window() {
        let week = chrono::Duration::days(7);
        let second = chrono::Duration::seconds(1);
        for (now, removed) in [
            (noon() + week + second, true),
            (noon() + week - second, false),
        ] {
            let (_dir, repo) = init_repo();
            write_file(&repo, "b.txt", "fresh\n");
            let id = discard(&repo, &["b.txt"], noon());

            let gone = expire(Path::new(&repo), now).expect("expire");

            assert_eq!(gone, if removed { vec![id.clone()] } else { vec![] });
            assert_eq!(
                store_entries(&repo),
                if removed { vec![] } else { vec![id] }
            );
        }
    }

    #[test]
    fn expiry_removes_only_the_old_discards_and_the_partial_leftovers() {
        let (_dir, repo) = init_repo();
        write_file(&repo, "b.txt", "old\n");
        let old = discard(&repo, &["b.txt"], noon());
        let now = noon() + chrono::Duration::days(8);
        write_file(&repo, "c.txt", "recent\n");
        let recent = discard(&repo, &["c.txt"], now - chrono::Duration::days(1));
        let partial = store(&repo).join("20261204T101530Z-07.partial");
        fs::create_dir_all(partial.join("files")).unwrap();

        let gone = expire(Path::new(&repo), now).expect("expire");

        assert_eq!(gone, [old]);
        assert_eq!(store_entries(&repo), [recent]);
        assert!(!partial.exists());
    }
}
