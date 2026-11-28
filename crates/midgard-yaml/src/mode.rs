use std::path::Path;

use midgard_core::GameMode;

/// Reads `src/config/renewal.hpp` of an rAthena tree: an active `#define RENEWAL` means renewal.
pub fn detect_mode(root: &Path) -> Option<GameMode> {
    let defines = |rel: &str, name: &str| {
        std::fs::read_to_string(root.join(rel)).ok().map(|text| {
            text.lines().any(|l| {
                let mut words = l.split_whitespace();
                words.next() == Some("#define") && words.next() == Some(name)
            })
        })
    };
    let renewal = defines("src/config/renewal.hpp", "RENEWAL")?;
    // rAthena includes src/custom/defines_pre.hpp before src/config/renewal.hpp, whose RENEWAL block is
    // `#ifndef PRERE`: a PRERE there (or in core.hpp / renewal.hpp itself) switches the whole server to
    // pre-renewal. (`./configure --enable-prere` sets it as a compiler flag, which only `mode` in the config covers.)
    let prere = [
        "src/custom/defines_pre.hpp",
        "src/config/core.hpp",
        "src/config/renewal.hpp",
    ]
    .iter()
    .any(|f| defines(f, "PRERE") == Some(true));
    Some(if renewal && !prere {
        GameMode::Renewal
    } else {
        GameMode::PreRenewal
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn commented_define_means_pre_renewal() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("src/config")).unwrap();
        let f = dir.path().join("src/config/renewal.hpp");
        std::fs::write(&f, "#ifndef X\n//#define RENEWAL\n#define RENEWAL_CAST\n").unwrap();
        assert_eq!(detect_mode(dir.path()), Some(GameMode::PreRenewal));
        std::fs::write(&f, "//#define PRERE\n#ifndef PRERE\n#define RENEWAL\n").unwrap();
        assert_eq!(detect_mode(dir.path()), Some(GameMode::Renewal));
        // Some forks: renewal.hpp untouched, PRERE set in src/custom/defines_pre.hpp.
        std::fs::create_dir_all(dir.path().join("src/custom")).unwrap();
        std::fs::write(
            dir.path().join("src/custom/defines_pre.hpp"),
            "// Pre-renewal mode\n#define PRERE\n",
        )
        .unwrap();
        assert_eq!(detect_mode(dir.path()), Some(GameMode::PreRenewal));
        std::fs::write(
            dir.path().join("src/custom/defines_pre.hpp"),
            "//#define PRERE\n",
        )
        .unwrap();
        assert_eq!(detect_mode(dir.path()), Some(GameMode::Renewal));
        assert_eq!(detect_mode(&dir.path().join("missing")), None);
    }
}
