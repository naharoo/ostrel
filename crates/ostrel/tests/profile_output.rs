//! The profile of the binary as a process: asked for in the environment, written when the process ends, and a
//! request the binary cannot honour is a refusal and never an ignored variable.

use std::error::Error;
use std::path::PathBuf;
use std::process::Command;

type Ok = Result<(), Box<dyn Error>>;

const OSTREL: &str = env!("CARGO_BIN_EXE_ostrel");
const OUTPUT_VAR: &str = "OSTREL_PROFILE_OUTPUT";

fn output_path(name: &str) -> PathBuf {
    std::path::Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join(format!("{name}-{}.folded", uuid::Uuid::now_v7()))
}

#[test]
fn an_empty_variable_is_refused_with_exit_one_and_the_reason_on_stderr() -> Ok {
    let ran = Command::new(OSTREL)
        .arg("version")
        .env(OUTPUT_VAR, "")
        .output()?;

    assert_eq!(ran.status.code(), Some(1), "{ran:?}");
    assert_eq!(
        String::from_utf8(ran.stderr)?,
        "OSTREL_PROFILE_OUTPUT is set to the empty string, which names no file\n"
    );
    assert_eq!(String::from_utf8(ran.stdout)?, "");
    Ok(())
}

#[cfg(feature = "profiling")]
#[test]
fn a_profiling_build_writes_the_file_the_variable_names_when_the_command_ends() -> Ok {
    let path = output_path("ends");

    let ran = Command::new(OSTREL)
        .arg("version")
        .env(OUTPUT_VAR, &path)
        .output()?;

    assert_eq!(ran.status.code(), Some(0), "{ran:?}");
    assert!(path.is_file(), "{} was not written", path.display());
    std::fs::remove_file(&path)?;
    Ok(())
}

#[cfg(feature = "profiling")]
#[test]
fn a_profile_that_cannot_be_written_fails_the_process_and_says_where() -> Ok {
    let path = output_path("unwritable")
        .join("missing")
        .join("node.folded");

    let ran = Command::new(OSTREL)
        .arg("version")
        .env(OUTPUT_VAR, &path)
        .output()?;

    assert_eq!(ran.status.code(), Some(1), "{ran:?}");
    let said = String::from_utf8(ran.stderr)?;
    assert!(
        said.starts_with(&format!(
            "the profile cannot be written to {}: ",
            path.display()
        )),
        "{said}"
    );
    Ok(())
}

#[cfg(not(feature = "profiling"))]
#[test]
fn a_build_without_profiling_refuses_a_variable_naming_a_file_and_writes_none() -> Ok {
    let path = output_path("refused");

    let ran = Command::new(OSTREL)
        .arg("version")
        .env(OUTPUT_VAR, &path)
        .output()?;

    assert_eq!(ran.status.code(), Some(1), "{ran:?}");
    assert_eq!(
        String::from_utf8(ran.stderr)?,
        format!(
            "OSTREL_PROFILE_OUTPUT is set to {path:?} but this binary was built without the `profiling` feature, so it would write no profile: unset it or build with `--features profiling`\n"
        )
    );
    assert!(!path.exists());
    Ok(())
}
