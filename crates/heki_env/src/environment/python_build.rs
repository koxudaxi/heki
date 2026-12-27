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
        let Some((tag, suffix)) = tags.rsplit_once('.') else {
            return true;
        };
        let (abi, platform) = match tag.split_once('-') {
            Some(("cpython", rest)) => (rest.split('-').next().unwrap_or(rest), None),
            Some((abi, platform)) => (abi, Some(platform)),
            None => (tag, None),
        };
        let since_315 = self.version >= PythonVersion::PY315;
        let of_build = |free_threaded| self.free_threaded.is_none_or(|own| own == free_threaded);
        let PythonVersion { major, minor } = self.version;
        let numbered = |abi: &str| match abi.strip_prefix(&format!("{major}{minor}")) {
            // A debug build also imports the modules of the release build.
            Some("" | "d") => of_build(false),
            Some("t" | "td") => of_build(true),
            _ => false,
        };
        if suffix.eq_ignore_ascii_case("pyd") {
            // Windows has no tag for the stable ABI.
            return (abi.strip_prefix("cp")).is_some_and(|abi| platform.is_some() && numbered(abi));
        }
        match abi {
            "abi3" if since_315 => of_build(false),
            "abi3" => platform.is_none(),
            "abi3t" => since_315,
            _ => tag.starts_with("cpython-") && numbered(abi),
        }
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
        let build = |version, free_threaded| PythonBuild {
            version,
            free_threaded: Some(free_threaded),
        };
        let py314 = [
            &format!("cpython-314-{LINUX}"),
            "cpython-314-darwin.so",
            "cpython-314.so",
            "cpython-314d-darwin.so",
            "cp314-win_amd64.pyd",
        ];
        let py314t = [
            &format!("cpython-314t-{LINUX}"),
            "cpython-314td-darwin.so",
            "cp314t-win_arm64.pyd",
        ];
        let py315 = [&format!("cpython-315-{LINUX}"), "cp315-win32.pyd"];
        let py315t = [&format!("cpython-315t-{LINUX}"), "cp315t-win32.pyd"];
        let abi3_on = [&*format!("abi3-{LINUX}")];
        let abi3t = [&*format!("abi3t-{LINUX}"), "abi3t.so"];
        let of_none = [
            &format!("cpython-312-{LINUX}"),
            "cpython-31.so",
            "cpython-3140-darwin.so",
            "cpython-314x-darwin.so",
            "314-darwin.so",
            "cp314.pyd",
            "abi3.pyd",
            "pypy311-pp73-darwin.so",
            "other.so",
        ];
        let every: [(&[&str], [bool; 4]); 9] = [
            (&["so", "pyd", "SO"], [true; 4]),
            (&["abi3.so"], [true, true, true, false]),
            (&abi3_on, [false, false, true, false]),
            (&abi3t, [false, false, true, true]),
            (&py314, [true, false, false, false]),
            (&py314t, [false, true, false, false]),
            (&py315, [false, false, true, false]),
            (&py315t, [false, false, false, true]),
            (&of_none, [false; 4]),
        ];
        let builds = [
            build(PythonVersion::PY314, false),
            build(PythonVersion::PY314, true),
            build(PythonVersion::PY315, false),
            build(PythonVersion::PY315, true),
        ];
        for (tags, expected) in every {
            for tags in tags {
                assert_eq!(builds.map(|build| build.imports(tags)), expected, "{tags}");
                let either = [PythonVersion::PY314, PythonVersion::PY315]
                    .map(|version| PythonBuild::from(version).imports(tags));
                let of_both = [expected[0] || expected[1], expected[2] || expected[3]];
                assert_eq!(either, of_both, "{tags}");
            }
        }
    }
}
