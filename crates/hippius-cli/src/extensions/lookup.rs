//! Where `hippius` finds an extension's program, and whether it is safe to run (contract v1,
//! amendment E).
//!
//! Two places only: the directory of `hippius`'s own executable, and the `current` link of
//! the directory `hippius drive install` installs into, `~/.hippius/extensions/<name>/`. No
//! `PATH` scan and no guessed prefix: a program another user, or a repository's `.envrc`, put
//! on the search path must not receive the token (tenet 8).

use std::fs;
use std::path::{Path, PathBuf};

use hippius::Result;
use serde_json::json;

use super::Extension;

/// The canonical path of `extension`'s program, checked safe to run, or `None` when neither
/// place holds it. The caller runs that exact path, never the name.
///
/// # Errors
///
/// `usage` when a place holds it but it is not safe to run ([`unsafe_program`]).
pub(crate) fn find(extension: &Extension) -> Result<Option<PathBuf>> {
    // The canonical path, so a symlink to `hippius` is read as the program it points at.
    let exe = std::env::current_exe().and_then(fs::canonicalize).ok();
    // An install directory that is not a directory (no `~/.hippius`, or a file there) holds
    // no extension.
    let home = super::install_dir(extension).filter(|home| home.is_dir());
    let places = places(exe.as_deref(), home.as_deref(), extension.binary);
    let hippius_owner = exe.as_deref().and_then(owner);
    for place in places {
        if let Some(program) = canonical_if_present(&place)? {
            return checked(&place, program, extension, hippius_owner).map(Some);
        }
    }
    Ok(None)
}

/// Where `binary` is looked for, in order, given `exe`, the canonical path of `hippius`, and
/// `home`, the extension's install directory: beside `hippius`, then `home`'s `current` link.
pub(crate) fn places(exe: Option<&Path>, home: Option<&Path>, binary: &str) -> Vec<PathBuf> {
    let beside = exe.and_then(Path::parent).map(|dir| dir.join(binary));
    let installed = home.map(|home| home.join("current").join(binary));
    beside.into_iter().chain(installed).collect()
}

/// Checks `program`, a path [`find`] returned for `binary`, again, right before it runs: it
/// must still be its own canonical path and still be safe, so a swap between the lookup and
/// the exec is refused rather than run.
///
/// # Errors
///
/// `usage` when it is no longer safe to run ([`unsafe_program`]).
pub(crate) fn recheck(program: &Path, extension: &Extension) -> Result<()> {
    let hippius_owner = std::env::current_exe()
        .and_then(fs::canonicalize)
        .ok()
        .as_deref()
        .and_then(owner);
    match canonical_if_present(program)? {
        Some(canonical) if canonical == program => {
            checked(program, canonical, extension, hippius_owner).map(drop)
        }
        _ => Err(unsafe_program(program, "it changed since hippius found it")),
    }
}

/// The refusal of a program `hippius` will not run: `usage`, with the path and why in the
/// details.
pub(crate) fn unsafe_program(path: &Path, reason: &str) -> hippius::Error {
    hippius::Error::usage(
        format!("`{}` is not safe to run: {reason}", path.display()),
        "ask the user to reinstall the extension (`hippius drive install`), or to make it and \
         its directory writable only by their owner",
    )
    .with_details(json!({
        "path": path.display().to_string(),
        "reason": reason,
    }))
}

/// What a checked path must be.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Kind {
    /// The program: a regular file.
    Program,
    /// A directory its code is loaded from.
    Directory,
}

/// Why a path whose owner and mode bits are `stat` (`None` when they cannot be read) is not
/// safe for a process of `euid` to run or load code from, or `None`. Its owner must be that
/// user, root, or the owner of `hippius`'s own executable (`hippius_owner`: a Homebrew prefix often
/// belongs to another user than the one who runs it), and it must not be writable by every
/// user. A group-writable one is accepted, since a package manager's prefix often is.
pub(crate) fn unsafe_reason(
    stat: Option<(u32, u32)>,
    kind: Kind,
    euid: u32,
    hippius_owner: Option<u32>,
) -> Option<String> {
    const FILE_TYPE: u32 = 0o170_000;
    const REGULAR_FILE: u32 = 0o100_000;
    let Some((owner, mode)) = stat else {
        return Some("it cannot be read".to_owned());
    };
    if kind == Kind::Program && mode & FILE_TYPE != REGULAR_FILE {
        return Some("it is not a regular file".to_owned());
    }
    if mode & 0o002 != 0 {
        return Some("it is writable by every user".to_owned());
    }
    let trusted = owner == euid || owner == 0 || Some(owner) == hippius_owner;
    (!trusted).then(|| {
        format!(
            "it belongs to the user {owner}, who is not this user, root, or the owner of hippius"
        )
    })
}

#[cfg(unix)]
fn owner(path: &Path) -> Option<u32> {
    use std::os::unix::fs::MetadataExt as _;
    fs::metadata(path).ok().map(|metadata| metadata.uid())
}

/// `program`, the canonical path of `place`, when it is named after `extension`'s program and
/// it, its directory, the directory `place` itself is in, and the `_internal` directory a
/// one-directory build loads its code from beside it (with that build's `base_library.zip`),
/// are safe to run ([`unsafe_reason`]); and, when it is in the install directory or `place` is
/// there ([`super::install_dir`]), it is in a version directory right under it, and that directory
/// is open to this user only ([`installed_reason`]).
///
/// The name keeps a link beside `hippius` from pointing at another program that passes the
/// owner check, such as `/bin/sh`; the link's own directory keeps a link someone else put
/// there from running.
#[cfg(unix)]
fn checked(
    place: &Path,
    program: PathBuf,
    extension: &Extension,
    hippius_owner: Option<u32>,
) -> Result<PathBuf> {
    use std::os::unix::fs::MetadataExt as _;
    let binary = extension.binary;
    if program.file_name().is_none_or(|name| name != binary) {
        return Err(unsafe_program(
            place,
            &format!("it is not a program named `{binary}`"),
        ));
    }
    let euid = rustix::process::geteuid().as_raw();
    let dir = program.parent().map(Path::to_path_buf).unwrap_or_default();
    let install_dir = super::install_dir(extension);
    let home = install_dir
        .as_deref()
        .map(canonical_if_present)
        .transpose()?
        .flatten();
    // The install directory's `current` must lead into it, to a version directory; any
    // program that resolves into it is held to the same rule.
    let from_home = install_dir.is_some_and(|install_dir| place.starts_with(install_dir));
    if let Some(home) = home.filter(|home| from_home || program.starts_with(home)) {
        let stat = fs::metadata(&home)
            .ok()
            .map(|metadata| (metadata.uid(), metadata.mode()));
        if let Some((path, reason)) = installed_reason(&home, &dir, stat, euid) {
            return Err(unsafe_program(&path, &reason));
        }
    }
    // A place always has a parent: it is a directory joined with the program's name.
    let place_dir = place
        .parent()
        .map(canonical_if_present)
        .transpose()?
        .flatten();
    // The build's code, which the program loads after it starts: as much the program as the
    // file itself. Canonical, so a symlink to it is checked where it points.
    let internal = canonical_if_present(&dir.join("_internal"))?;
    let library = match &internal {
        Some(internal) => canonical_if_present(&internal.join("base_library.zip"))?,
        None => None,
    };
    let paths = [
        (Some(&program), Kind::Program),
        (Some(&dir), Kind::Directory),
        (place_dir.as_ref(), Kind::Directory),
        (internal.as_ref(), Kind::Directory),
        (library.as_ref(), Kind::Program),
    ];
    for (path, kind) in paths {
        let Some(path) = path else { continue };
        let stat = fs::metadata(path)
            .ok()
            .map(|metadata| (metadata.uid(), metadata.mode()));
        if let Some(reason) = unsafe_reason(stat, kind, euid, hippius_owner) {
            return Err(unsafe_program(path, &reason));
        }
    }
    Ok(program)
}

/// Why a program in `dir`, inside `home`, the canonical install directory whose owner and mode
/// bits are `stat`, is not one `hippius drive install` put there, as the path to name and the
/// reason; or `None`. `dir` must be a version directory (`0.4.0`) right under `home`, which
/// the `current` link may point to and nothing else may, and `home` must belong to this user
/// and be open to no one else, since whoever can write there chooses the program.
pub(crate) fn installed_reason(
    home: &Path,
    dir: &Path,
    stat: Option<(u32, u32)>,
    euid: u32,
) -> Option<(PathBuf, String)> {
    let in_version_dir = dir.parent() == Some(home)
        && dir
            .file_name()
            .and_then(|name| name.to_str())
            .and_then(super::install::parse_version)
            .is_some();
    if !in_version_dir {
        return Some((
            dir.to_path_buf(),
            format!(
                "it is not a version directory of `{}`, where `hippius drive install` puts \
                 the extension",
                home.display()
            ),
        ));
    }
    let Some((owner, mode)) = stat else {
        return Some((home.to_path_buf(), "it cannot be read".to_owned()));
    };
    if owner != euid || mode & 0o077 != 0 {
        return Some((
            home.to_path_buf(),
            "it is not a directory that only this user owns and can open (mode 0700)".to_owned(),
        ));
    }
    None
}

/// The canonical path of `path`, or `None` when nothing is there; any other failure to
/// resolve it (a symlink loop, a directory that cannot be read) is a refusal, not an absence.
fn canonical_if_present(path: &Path) -> Result<Option<PathBuf>> {
    match fs::canonicalize(path) {
        Ok(canonical) => Ok(Some(canonical)),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(unsafe_program(
            path,
            &format!("it cannot be resolved: {error}"),
        )),
    }
}

#[cfg(not(unix))]
fn owner(_: &Path) -> Option<u32> {
    None
}

/// No release of `hippius` for another system runs an extension (tenet 13 ships no such
/// binary), so a program found there is refused rather than run unchecked.
#[cfg(not(unix))]
fn checked(_: &Path, program: PathBuf, _: &Extension, _: Option<u32>) -> Result<PathBuf> {
    Err(unsafe_program(
        &program,
        "hippius runs extensions only on Linux and macOS",
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The owner must be the user, root, or `hippius`'s owner; every-user-writable is refused
    /// whoever owns it, and group-writable is not. The program must be a regular file, and a
    /// path that cannot be read is refused.
    #[test]
    fn the_owner_and_mode_decide_whether_a_file_is_safe() {
        let euid = 1000;
        let program =
            |owner, mode, hippius| unsafe_reason(Some((owner, mode)), Kind::Program, euid, hippius);
        assert_eq!(program(1000, 0o100_755, None), None);
        assert_eq!(program(0, 0o100_755, None), None);
        assert_eq!(program(1001, 0o100_775, Some(1001)), None);
        assert_eq!(
            unsafe_reason(Some((1000, 0o040_775)), Kind::Directory, euid, Some(1001)),
            None
        );
        assert_eq!(
            program(1002, 0o100_755, Some(1001)).as_deref(),
            Some(
                "it belongs to the user 1002, who is not this user, root, or the owner of hippius"
            )
        );
        assert!(program(1002, 0o100_755, None).is_some());
        for owner in [0, 1000, 1001] {
            assert_eq!(
                program(owner, 0o100_757, Some(1001)).as_deref(),
                Some("it is writable by every user")
            );
        }
        assert_eq!(
            program(1000, 0o040_755, None).as_deref(),
            Some("it is not a regular file")
        );
        assert_eq!(
            unsafe_reason(None, Kind::Directory, euid, None).as_deref(),
            Some("it cannot be read")
        );
    }

    /// Beside `hippius` first; then the `current` link of the install directory. Either may
    /// be unknown.
    #[test]
    fn the_places_are_beside_hippius_and_the_install_directory() {
        let at = |exe: Option<&str>, home: Option<&str>| {
            places(exe.map(Path::new), home.map(Path::new), "hippius-drive")
        };
        assert_eq!(
            at(
                Some("/home/u/.local/bin/hippius"),
                Some("/home/u/.hippius/extensions/drive")
            ),
            [
                PathBuf::from("/home/u/.local/bin/hippius-drive"),
                PathBuf::from("/home/u/.hippius/extensions/drive/current/hippius-drive"),
            ]
        );
        assert_eq!(
            at(None, Some("/h/.hippius/extensions/drive")),
            [PathBuf::from(
                "/h/.hippius/extensions/drive/current/hippius-drive"
            )]
        );
        assert_eq!(at(Some("/"), None), [] as [PathBuf; 0]);
    }

    /// A program in the install directory must sit in a version directory right under it,
    /// and the directory must be this user's and open to no one else.
    #[test]
    fn an_installed_program_is_in_a_version_directory_of_a_private_home() {
        let home = Path::new("/h/.hippius/extensions/drive");
        let euid = 1000;
        let private = Some((1000, 0o040_700));
        let version = home.join("0.4.0");
        assert_eq!(installed_reason(home, &version, private, euid), None);
        for dir in [
            home.to_path_buf(),
            home.join("current"),
            home.join("0.4"),
            home.join("0.4.0/sub"),
            PathBuf::from("/elsewhere/0.4.0"),
        ] {
            let (path, reason) = installed_reason(home, &dir, private, euid).unwrap();
            assert_eq!(path, dir);
            assert!(
                reason.starts_with("it is not a version directory of "),
                "{reason}"
            );
        }
        for stat in [
            Some((1000, 0o040_750)),
            Some((1000, 0o040_701)),
            Some((0, 0o040_700)),
        ] {
            let (path, reason) = installed_reason(home, &version, stat, euid).unwrap();
            assert_eq!(path, home);
            assert_eq!(
                reason,
                "it is not a directory that only this user owns and can open (mode 0700)"
            );
        }
        assert_eq!(
            installed_reason(home, &version, None, euid).map(|(_, reason)| reason),
            Some("it cannot be read".to_owned())
        );
    }

    /// The refusal names the path and the reason in its details, not only in the message.
    #[test]
    fn an_unsafe_program_is_a_usage_error_with_the_path_and_reason() {
        let error = unsafe_program(
            Path::new("/x/hippius-drive"),
            "it is writable by every user",
        );
        assert_eq!(error.code(), hippius::Code::Usage);
        assert_eq!(
            error.message(),
            "`/x/hippius-drive` is not safe to run: it is writable by every user"
        );
        assert_eq!(
            error.details(),
            Some(&json!({"path": "/x/hippius-drive", "reason": "it is writable by every user"}))
        );
    }

    /// A program that is gone, or whose path no longer resolves to itself, is refused right
    /// before it would run.
    #[test]
    fn a_program_that_changed_since_the_lookup_is_refused() {
        let drive = &super::super::EXTENSIONS[0];
        let error = recheck(Path::new("/nonexistent/hippius-drive"), drive).unwrap_err();
        assert_eq!(error.code(), hippius::Code::Usage);
        assert_eq!(
            error.details(),
            Some(&json!({
                "path": "/nonexistent/hippius-drive",
                "reason": "it changed since hippius found it",
            }))
        );
        // `/bin/../bin/sh` resolves to another path than itself.
        let error = recheck(Path::new("/bin/../bin/sh"), drive).unwrap_err();
        assert_eq!(
            error.details().unwrap()["reason"],
            "it changed since hippius found it"
        );
    }

    /// Nothing there is absent; a path that cannot be resolved for another reason is refused
    /// with that reason.
    #[test]
    fn only_a_missing_path_is_absent() {
        assert_eq!(
            canonical_if_present(Path::new("/nonexistent/x")).unwrap(),
            None
        );
        assert!(canonical_if_present(Path::new("/")).unwrap().is_some());
        // A path through a regular file is `NotADirectory`, not `NotFound`.
        let error = canonical_if_present(Path::new("/dev/null/x")).unwrap_err();
        assert_eq!(error.code(), hippius::Code::Usage);
        let reason = error.details().unwrap()["reason"]
            .as_str()
            .unwrap()
            .to_owned();
        assert!(reason.starts_with("it cannot be resolved: "), "{reason}");
    }

    /// The unit test binary has no extension beside it, and no install directory holds one
    /// named so.
    #[test]
    fn no_extension_is_found_beside_the_test_binary() {
        let absent = Extension {
            name: "absent-extension-for-a-test",
            binary: "hippius-absent",
            ..super::super::EXTENSIONS[0]
        };
        assert!(find(&absent).unwrap().is_none());
    }
}
