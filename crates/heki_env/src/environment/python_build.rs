//! Which extension modules a build of CPython imports, by the tags in their file names.

use crate::PythonVersion;

/// A build of CPython 3.8 or later, as far as the file names of the extension modules it imports
/// depend on it ([`super::native_extensions_for`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PythonBuild {
    pub version: PythonVersion,
    /// Whether it is a free-threaded build (`python3.14t`). `None` where that is not known: the
    /// files of both builds count then.
    pub free_threaded: Option<bool>,
}

impl From<PythonVersion> for PythonBuild {
    fn from(version: PythonVersion) -> Self {
        Self {
            version,
            free_threaded: None,
        }
    }
}

impl PythonBuild {
    /// Whether it looks for a file whose name is that of the module, a `.` and `tags`
    /// (`cpython-314-darwin.so`): `importlib.machinery.EXTENSION_SUFFIXES`, on any platform.
    pub(super) fn imports(self, tags: &str) -> bool {
        let PythonVersion { major, minor } = self.version;
        let number = format!("{major}{minor}");
        let gil = self.free_threaded != Some(true);
        let free_threaded =
            self.free_threaded != Some(false) && self.version >= PythonVersion::PY313;
        // Python on Windows compares all after the first `.` without case.
        let windows = tags.to_ascii_lowercase();
        if tags == "so" || windows == "pyd" {
            return true;
        }
        if let Some(tag) = windows.strip_suffix(".pyd") {
            // Every tag names a platform, and none the stable ABI or a debug build.
            return (gil && tag.starts_with(&format!("cp{number}-")))
                || (free_threaded && tag.starts_with(&format!("cp{number}t-")));
        }
        let Some(tag) = tags.strip_suffix(".so") else {
            return false;
        };
        let since_315 = self.version >= PythonVersion::PY315;
        let forms = [
            (format!("cpython-{number}"), gil),
            // A debug build, which also imports the modules of the release build.
            (format!("cpython-{number}d"), gil),
            (format!("cpython-{number}t"), free_threaded),
            (format!("cpython-{number}td"), free_threaded),
            // With a platform, and not for a free-threaded build, only from 3.15 on.
            (
                "abi3".to_owned(),
                if since_315 { gil } else { tag == "abi3" },
            ),
            ("abi3t".to_owned(), since_315),
        ];
        forms.iter().any(|(abi, imported)| {
            let platform = tag.strip_prefix(abi.as_str());
            *imported && platform.is_some_and(|rest| rest.is_empty() || rest.starts_with('-'))
        })
    }
}

#[cfg(test)]
mod tests {
    use super::PythonBuild;
    use crate::PythonVersion;

    /// `importlib.machinery.EXTENSION_SUFFIXES` of the builds, without the first `.`, and the
    /// suffixes of other builds. Those of a debug build are read from its `configure`.
    #[test]
    fn suffixes_are_those_the_builds_have() {
        const LINUX: &str = "x86_64-linux-gnu.so";
        let py312 = [
            &format!("cpython-312-{LINUX}"),
            "cpython-312d-darwin.so",
            "cp312-win_amd64.pyd",
        ];
        let py314 = [
            &format!("cpython-314-{LINUX}"),
            "cpython-314-darwin.so",
            "cpython-314.so",
            "cpython-314d-darwin.so",
            "cp314-win_amd64.pyd",
            "CP314-WIN_AMD64.PYD",
        ];
        let py314t = [
            &format!("cpython-314t-{LINUX}"),
            "cpython-314td-darwin.so",
            "cp314t-win_arm64.pyd",
            "cp314T-win_arm64.Pyd",
        ];
        let py315 = [&format!("cpython-315-{LINUX}"), "cp315-win32.pyd"];
        let py315t = [&format!("cpython-315t-{LINUX}"), "cp315t-win32.pyd"];
        let abi3_on = [&*format!("abi3-{LINUX}")];
        let abi3t = [&*format!("abi3t-{LINUX}"), "abi3t.so"];
        let of_none = [
            &format!("cpython-311-{LINUX}"),
            // Free-threaded builds start with 3.13.
            &format!("cpython-312t-{LINUX}"),
            "cpython-312td-darwin.so",
            "cp312t-win_amd64.pyd",
            "cpython-31.so",
            "cpython-3140-darwin.so",
            "cpython-314x-darwin.so",
            "cpython-abi3.so",
            "cpython-abi3-darwin.so",
            "cpython-abi3t.so",
            "CPYTHON-314-darwin.so",
            "314-darwin.so",
            "SO",
            "cp314.pyd",
            "cp314d-win_amd64.pyd",
            "cp314td-win_amd64.pyd",
            "cpython-314-win_amd64.pyd",
            "cp314-darwin.so",
            "abi3.pyd",
            "pypy311-pp73-darwin.so",
            "other.so",
        ];
        let builds = [
            (PythonVersion::PY312, false),
            (PythonVersion::PY314, false),
            (PythonVersion::PY314, true),
            (PythonVersion::PY315, false),
            (PythonVersion::PY315, true),
        ];
        let every: [(&[&str], [bool; 5]); 10] = [
            (&["so", "pyd", "PYD"], [true; 5]),
            (&["abi3.so"], [true, true, true, true, false]),
            (&abi3_on, [false, false, false, true, false]),
            (&abi3t, [false, false, false, true, true]),
            (&py312, [true, false, false, false, false]),
            (&py314, [false, true, false, false, false]),
            (&py314t, [false, false, true, false, false]),
            (&py315, [false, false, false, true, false]),
            (&py315t, [false, false, false, false, true]),
            (&of_none, [false; 5]),
        ];
        for (tags, expected) in every {
            for tags in tags {
                let imports = |version, free_threaded| {
                    let build = PythonBuild {
                        version,
                        free_threaded,
                    };
                    build.imports(tags)
                };
                let of_each = builds.map(|(version, free)| imports(version, Some(free)));
                assert_eq!(of_each, expected, "{tags}");
                for version in [
                    PythonVersion::PY312,
                    PythonVersion::PY314,
                    PythonVersion::PY315,
                ] {
                    let of_either = (builds.iter().zip(expected))
                        .any(|((own, _), imported)| *own == version && imported);
                    assert_eq!(imports(version, None), of_either, "{tags} for {version:?}");
                }
            }
        }
    }
}
