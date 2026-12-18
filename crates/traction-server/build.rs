use std::{env, fs, path::Path, process::Command};

fn git(root: &Path, args: &[&str]) -> Option<String> {
    let output = Command::new("git")
        .current_dir(root)
        .args(args)
        .output()
        .ok()?;
    output.status.success().then(|| {
        String::from_utf8(output.stdout)
            .expect("Git returned invalid UTF-8")
            .trim()
            .to_owned()
    })
}

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-env-changed=TRACTION_CORRESPONDING_SOURCE_URL");
    let manifest_dir = env::var("CARGO_MANIFEST_DIR").expect("Cargo manifest directory");
    let root = Path::new(&manifest_dir).join("../..");
    let revision_file = root.join("SOURCE-REVISION");
    let revision = if revision_file.exists() {
        println!("cargo:rerun-if-changed={}", revision_file.display());
        fs::read_to_string(revision_file).expect("read SOURCE-REVISION")
    } else {
        // Follow HEAD and its ref so reusing a Cargo target directory still
        // embeds the revision being built. --git-path also supports worktrees.
        let head_ref = git(&root, &["symbolic-ref", "-q", "HEAD"]);
        for name in [Some("HEAD"), Some("packed-refs"), head_ref.as_deref()]
            .into_iter()
            .flatten()
        {
            if let Some(path) = git(
                &root,
                &["rev-parse", "--path-format=absolute", "--git-path", name],
            ) && (name != "packed-refs" || Path::new(&path).exists())
            {
                println!("cargo:rerun-if-changed={path}");
            }
        }
        git(&root, &["rev-parse", "HEAD"])
            .expect("build from Git or the corresponding-source archive")
    };
    let revision = revision.trim();
    assert!(
        revision.len() == 40
            && revision
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)),
        "invalid source revision"
    );
    let version = env!("CARGO_PKG_VERSION");
    let archive = format!("/traction-source-{revision}.tar.gz");
    let offer = match env::var("TRACTION_CORRESPONDING_SOURCE_URL") {
        Ok(value) => value,
        Err(env::VarError::NotPresent) => {
            format!("https://github.com/rubixnet/bounty/releases/download/v{version}{archive}")
        }
        Err(error) => panic!("invalid corresponding-source URL: {error}"),
    };
    let url = url::Url::parse(&offer).expect("valid corresponding-source URL");
    assert!(
        url.scheme() == "https"
            && url.username().is_empty()
            && url.password().is_none()
            && url.path().ends_with(&archive)
            && url.query().is_none()
            && url.fragment().is_none(),
        "the corresponding-source URL must identify the exact HTTPS archive"
    );
    println!("cargo:rustc-env=TRACTION_SOURCE_URL={url}");
}
