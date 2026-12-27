//! The extension modules an environment holds and how each is initialized, read from the symbol
//! tables of their files. No module is loaded and no interpreter is run. Three formats are read,
//! each as far as this needs it: ELF (Linux, 32 and 64 bit, both byte orders), Mach-O (macOS,
//! thin and universal), and PE (Windows). A file is read in parts, each checked against its length
//! and against a limit on all of them, so a damaged one costs little and stops nothing.

use super::{PythonBuild, Root};
use serde::{Deserialize, Serialize};
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

/// An extension module below a root ([`native_extensions`]).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NativeExtension {
    /// The name it is imported by when its root is on `sys.path` (`numpy._core._multiarray_umath`).
    pub module: String,
    /// Saving one that is not UTF-8 is an error.
    pub path: PathBuf,
    pub init: ModuleInit,
}

/// How an extension module is initialized (PEP 489), as far as its symbols show it: one of three
/// answers. Its use is to leave out the [`Self::SinglePhase`] modules early, before anything is
/// tried. [`Self::MultiPhase`] is no guarantee that a sub-interpreter can load the module: only
/// an import there tells.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum ModuleInit {
    /// The file imports `PyModuleDef_Init`, or it has the export hook of PEP 793
    /// (`PyModExport_NAME`, Python 3.15) and no `PyInit_NAME`.
    ///
    /// A sub-interpreter with a GIL of its own (PEP 684, PEP 734) loads only such modules, but far
    /// from all of them. A module says that it supports one in a slot that many leave out
    /// (`Py_mod_multiple_interpreters`), and it may stop with a check of its own (Cython, PyO3,
    /// NumPy). None of this is in the symbols.
    MultiPhase,
    /// The file imports `PyModule_Create2` and not `PyModuleDef_Init`: `PyInit_NAME` returns a
    /// finished module. A sub-interpreter with a GIL of its own refuses it. A module that has the
    /// export hook of PEP 793 beside such a `PyInit_NAME` is one of these too, although Python
    /// 3.15 takes that hook.
    SinglePhase,
    /// Neither, or the file could not be read as one of the three formats. Modules that take the
    /// finished module from another one are here: those mypyc compiles and those of cffi.
    Unknown,
}

/// The extension modules below `roots`, in the order of the roots and then by path: each `.so` or
/// `.pyd` that exports the hook Python calls for its file name (`PyInit_NAME` or
/// `PyModExport_NAME`), and each that could not be read. Whether a sub-interpreter can load one is
/// not answered ([`ModuleInit`]). Another shared library is left out, as is all below a directory
/// that has a `.` in its name (`numpy.libs`), which no import reaches, and a `.dylib`, which CPython
/// never imports. Links to files are followed, links to directories are not.
///
/// The tag in the file name is not compared with a Python: `x.cpython-313-darwin.so` is listed
/// for every environment that holds it. [`native_extensions_for`] is told the Python.
pub fn native_extensions(roots: &[Root]) -> Vec<NativeExtension> {
    below(roots, &|_| true)
}

/// Those of [`native_extensions`] whose file name `python` looks for, so that what another Python
/// left in a directory is not taken for a module of this one: `x.cpython-314-darwin.so`, `x.abi3.so`
/// and `x.so` for Python 3.14, and not `x.cpython-312-darwin.so`.
///
/// A module may be listed that is never imported. The platform in a name is not compared. Neither
/// are the files of one module: Python takes the first of `x.cpython-314-darwin.so`, `x.abi3.so`
/// and `x.so` in a directory, and all of them are listed. A file without a tag (`x.so`) may be of
/// any Python.
pub fn native_extensions_for(roots: &[Root], python: PythonBuild) -> Vec<NativeExtension> {
    below(roots, &|tags| python.imports(tags))
}

/// The extension modules below `roots` in the files that have `imported` tags after the name of
/// the module (`cpython-314-darwin.so`).
fn below(roots: &[Root], imported: &dyn Fn(&str) -> bool) -> Vec<NativeExtension> {
    (roots.iter())
        .flat_map(|root| {
            let mut found = Vec::new();
            let mut packages = vec![(root.path.clone(), String::new())];
            while let Some((dir, package)) = packages.pop() {
                add_in(&dir, &package, imported, &mut found, &mut packages);
            }
            found.sort_by(|a, b| a.path.cmp(&b.path));
            found
        })
        .collect()
}

/// Adds the extension modules in `dir` to `found`, and its directories to `packages`.
fn add_in(
    dir: &Path,
    package: &str,
    imported: &dyn Fn(&str) -> bool,
    found: &mut Vec<NativeExtension>,
    packages: &mut Vec<(PathBuf, String)>,
) {
    let entries = (dir.read_dir().into_iter().flatten().flatten())
        .filter_map(|entry| Some((entry.file_name().into_string().ok()?, entry.path())));
    for (name, path) in entries {
        let Some((stem, tags)) = name.split_once('.') else {
            if name != "__pycache__" && path.is_dir() && !path.is_symlink() {
                packages.push((path, format!("{package}{name}.")));
            }
            continue;
        };
        let suffix = tags.rsplit('.').next().unwrap_or_default();
        let native = ["so", "pyd"].map(|native| suffix.eq_ignore_ascii_case(native));
        if native == [false; 2] || stem.is_empty() || !imported(tags) || !path.is_file() {
            continue;
        }
        // The file of a package is imported by the name of its directory. A root is no package.
        let module = match stem {
            "__init__" if !package.is_empty() => package.trim_end_matches('.').to_owned(),
            _ => format!("{package}{stem}"),
        };
        let symbols = File::open(&path).ok().and_then(|file| {
            let len = file.metadata().ok()?.len();
            let name = module.rsplit('.').next()?;
            Symbols::of(&mut Image::new(file, len), name)
        });
        if let Some(init) = symbols.map_or(Some(ModuleInit::Unknown), Symbols::init) {
            found.push(NativeExtension { module, path, init });
        }
    }
}

/// What the symbol table of a file says of the module named after it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct Symbols {
    /// `PyInit_NAME` is exported.
    init_hook: bool,
    /// `PyModExport_NAME` is exported.
    export_hook: bool,
    /// `PyModuleDef_Init` is imported.
    module_def: bool,
    /// `PyModule_Create2` is imported.
    create: bool,
}

impl Symbols {
    /// The symbols of the module `name` in `image`, `None` when it cannot be read.
    fn of<R: Read + Seek>(image: &mut Image<R>, name: &str) -> Option<Self> {
        let hook = &hook_end(name);
        match image.part(0, 4)?[..] {
            [0x7f, b'E', b'L', b'F'] => elf(image, hook),
            [b'M', b'Z', ..] => pe(image, hook),
            [0xca, 0xfe, 0xba, 0xbe] => universal(image, hook, false),
            [0xca, 0xfe, 0xba, 0xbf] => universal(image, hook, true),
            _ => mach_o(image, 0, hook),
        }
    }

    /// How the module is initialized, `None` for a library that is no module.
    fn init(self) -> Option<ModuleInit> {
        // A Python before 3.15 calls `PyInit_NAME` also where the other hook is there.
        match self {
            Self {
                init_hook: false,
                export_hook,
                ..
            } => export_hook.then_some(ModuleInit::MultiPhase),
            Self {
                module_def: true, ..
            } => Some(ModuleInit::MultiPhase),
            Self { create: true, .. } => Some(ModuleInit::SinglePhase),
            _ => Some(ModuleInit::Unknown),
        }
    }

    fn add_import(&mut self, symbol: &[u8]) {
        self.module_def |= symbol == b"PyModuleDef_Init";
        self.create |= symbol == b"PyModule_Create2";
    }

    fn add_export(&mut self, symbol: &[u8], hook: &str) {
        self.init_hook |= symbol.strip_prefix(b"PyInit") == Some(hook.as_bytes());
        self.export_hook |= symbol.strip_prefix(b"PyModExport") == Some(hook.as_bytes());
    }

    fn add(&mut self, symbol: &[u8], defined: bool, hook: &str) {
        if defined {
            self.add_export(symbol, hook);
        } else {
            self.add_import(symbol);
        }
    }
}

/// What follows `PyInit` and `PyModExport` in the hooks of the module `name`: `_NAME`, or `U_` and
/// the name in Punycode when it is not ASCII, each with `_` for `-` (PEP 489).
fn hook_end(name: &str) -> String {
    if name.is_ascii() {
        return format!("_{name}").replace('-', "_");
    }
    format!("U_{}", punycode(name)).replace('-', "_")
}

/// The Punycode of `name` (RFC 3492), as the codec of Python writes it.
fn punycode(name: &str) -> String {
    const DIGITS: &[u8; 36] = b"abcdefghijklmnopqrstuvwxyz0123456789";
    let points: Vec<usize> = name.chars().map(|c| c as usize).collect();
    let mut out: String = name.chars().filter(char::is_ascii).collect();
    let plain = out.len();
    if plain > 0 {
        out.push('-');
    }
    let (mut from, mut delta, mut bias, mut done) = (128, 0, 72, plain);
    while let Some(next) = points.iter().copied().filter(|p| *p >= from).min() {
        delta += (next - from) * (done + 1);
        for point in &points {
            delta += usize::from(*point < next);
            if *point != next {
                continue;
            }
            let (mut rest, mut place) = (delta, 36);
            loop {
                let least = place.max(bias + 1).min(bias + 26) - bias;
                if rest < least {
                    break;
                }
                out.push(char::from(DIGITS[least + (rest - least) % (36 - least)]));
                rest = (rest - least) / (36 - least);
                place += 36;
            }
            out.push(char::from(DIGITS[rest]));
            delta /= if done == plain { 700 } else { 2 };
            done += 1;
            delta += delta / done;
            bias = 0;
            while delta > 455 {
                delta /= 35;
                bias += 36;
            }
            bias += 36 * delta / (delta + 38);
            delta = 0;
        }
        delta += 1;
        from = next + 1;
    }
    out
}

/// How much is read of one file. The symbols of a library of 480 MB take 7 MB.
const MAX_READ: u64 = 64 << 20;

/// The least a read counts, so that a damaged file does not cost a million small ones.
const MIN_READ: u64 = 1 << 10;

/// The longest name read where the format has no table of names.
const MAX_NAME: u64 = 512;

/// The most sections Windows loads a PE file with. Each address is looked up in all of them.
const MAX_SECTIONS: u64 = 96;

/// A file read in parts.
struct Image<R> {
    file: R,
    len: u64,
    /// How much may still be read.
    left: u64,
}

impl<R: Read + Seek> Image<R> {
    fn new(file: R, len: u64) -> Self {
        Self {
            file,
            len,
            left: MAX_READ,
        }
    }

    /// The `len` bytes at `at`, `None` when the file ends before or enough was read.
    fn part(&mut self, at: u64, len: u64) -> Option<Vec<u8>> {
        (at.checked_add(len)? <= self.len).then_some(())?;
        self.left = self.left.checked_sub(len.max(MIN_READ))?;
        let mut part = vec![0; usize::try_from(len).ok()?];
        self.file.seek(SeekFrom::Start(at)).ok()?;
        self.file.read_exact(&mut part).ok()?;
        Some(part)
    }

    /// The name at `at` that ends with a zero byte.
    fn name(&mut self, at: u64) -> Option<Vec<u8>> {
        let mut name = self.part(at, self.len.checked_sub(at)?.min(MAX_NAME))?;
        let end = name.iter().position(|b| *b == 0)?;
        name.truncate(end);
        Some(name)
    }
}

/// The order of the bytes of a number.
#[derive(Clone, Copy)]
enum Order {
    Little,
    Big,
}

impl Order {
    /// The number in the `size` bytes of `bytes` at `at`.
    fn number(self, bytes: &[u8], at: usize, size: usize) -> Option<u64> {
        let part = bytes.get(at..at.checked_add(size)?)?;
        let add = |number: u64, byte: &u8| number << 8 | u64::from(*byte);
        Some(match self {
            Self::Little => part.iter().rev().fold(0, add),
            Self::Big => part.iter().fold(0, add),
        })
    }
}

/// The symbol at `at` in a table of names, each of which ends with a zero byte, cut where it is
/// longer than any that counts for the hooks that end in `hook`: many may share one long end.
fn name_in<'n>(names: &'n [u8], at: u64, hook: &str) -> &'n [u8] {
    let longest = "_PyModuleDef_Init"
        .len()
        .max("_PyModExport".len() + hook.len());
    let rest = (usize::try_from(at).ok()).and_then(|at| names.get(at..));
    let rest = rest.unwrap_or_default();
    let mut parts = rest[..rest.len().min(longest + 1)].split(|b| *b == 0);
    parts.next().unwrap_or_default()
}

/// The dynamic symbols of an ELF file, `None` for one without a table of its sections: Python
/// loads it without, by a table this does not read.
fn elf<R: Read + Seek>(image: &mut Image<R>, hook: &str) -> Option<Symbols> {
    const DYNAMIC_SYMBOLS: u64 = 11;
    let header = image.part(0, 64)?;
    let wide = header[4] == 2;
    let order = if header[5] == 2 {
        Order::Big
    } else {
        Order::Little
    };
    // Where the numbers are that the two widths have in other places: the offset of the section
    // headers, and the size and count of them; in one of them the offset, the size and the link;
    // the size of a symbol and the section in it.
    let (word, table_at, size_at) = if wide {
        (8, 0x28, 0x3a)
    } else {
        (4, 0x20, 0x2e)
    };
    let places = if wide {
        [0x18, 0x20, 0x28]
    } else {
        [0x10, 0x14, 0x18]
    };
    let (symbol_size, section_at) = if wide { (24, 6) } else { (16, 14) };

    let table = order.number(&header, table_at, word)?;
    let size = order.number(&header, size_at, 2)?;
    let count = order.number(&header, size_at + 2, 2)?;
    let sections = image.part(table, size * count)?;
    let mut sections_by_index = sections.chunks_exact(usize::try_from(size.max(1)).ok()?);
    let section = |header: &[u8]| -> Option<[u64; 3]> {
        Some([
            order.number(header, places[0], word)?,
            order.number(header, places[1], word)?,
            order.number(header, places[2], 4)?,
        ])
    };
    let dynamic = (sections_by_index.clone())
        .find(|header| order.number(header, 4, 4) == Some(DYNAMIC_SYMBOLS))?;
    let [at, len, link] = section(dynamic)?;
    let [names_at, names_len, _] = section(sections_by_index.nth(usize::try_from(link).ok()?)?)?;
    let table = image.part(at, len)?;
    let names = image.part(names_at, names_len)?;
    let mut symbols = Symbols::default();
    for symbol in table.chunks_exact(symbol_size) {
        let defined = order.number(symbol, section_at, 2)? != 0;
        let at = order.number(symbol, 0, 4)?;
        symbols.add(name_in(&names, at, hook), defined, hook);
    }
    Some(symbols)
}

/// The symbols of a universal file: those of its Mach-O files when they agree on how the module
/// is initialized.
fn universal<R: Read + Seek>(image: &mut Image<R>, hook: &str, wide: bool) -> Option<Symbols> {
    let count = Order::Big.number(&image.part(4, 4)?, 0, 4)?;
    let (size, word) = if wide { (32, 8) } else { (20, 4) };
    let files = image.part(8, count * size)?;
    let mut all: Option<Symbols> = None;
    for file in files.chunks_exact(usize::try_from(size).ok()?) {
        let symbols = mach_o(image, Order::Big.number(file, 8, word)?, hook)?;
        if all.is_some_and(|all| all.init() != symbols.init()) {
            return None;
        }
        all = Some(symbols);
    }
    all
}

/// The external symbols of the Mach-O file at `base`, `None` for one without a table of them.
fn mach_o<R: Read + Seek>(image: &mut Image<R>, base: u64, hook: &str) -> Option<Symbols> {
    const SYMBOL_TABLE: u64 = 2;
    let header = image.part(base, 28)?;
    let (order, wide) = match header[..4] {
        [0xce, 0xfa, 0xed, 0xfe] => (Order::Little, false),
        [0xcf, 0xfa, 0xed, 0xfe] => (Order::Little, true),
        [0xfe, 0xed, 0xfa, 0xce] => (Order::Big, false),
        [0xfe, 0xed, 0xfa, 0xcf] => (Order::Big, true),
        _ => return None,
    };
    let (header_size, symbol_size) = if wide { (32, 16) } else { (28, 12) };
    let commands = image.part(base + header_size, order.number(&header, 20, 4)?)?;
    let mut rest = commands.as_slice();
    let mut symbols = None;
    while !rest.is_empty() {
        let size = usize::try_from(order.number(rest, 4, 4)?).ok()?;
        if order.number(rest, 0, 4)? == SYMBOL_TABLE {
            let field = |at: usize| order.number(rest, at, 4);
            let table = image.part(base + field(8)?, field(12)? * symbol_size)?;
            let names = image.part(base + field(16)?, field(20)?)?;
            let symbols = symbols.get_or_insert_with(Symbols::default);
            for symbol in table.chunks_exact(usize::try_from(symbol_size).ok()?) {
                // The bits of `n_type`: one for debuggers (0xe0), one seen outside the file (1).
                let kind = symbol[4];
                if kind & 0xe0 != 0 || kind & 1 == 0 {
                    continue;
                }
                let at = order.number(symbol, 0, 4)?;
                if let Some(symbol) = name_in(&names, at, hook).strip_prefix(b"_") {
                    symbols.add(symbol, kind & 0x0e != 0, hook);
                }
            }
        }
        rest = rest.get(size.max(8)..)?;
    }
    symbols
}

/// The names a PE file exports, and those it imports from a library of Python.
fn pe<R: Read + Seek>(image: &mut Image<R>, hook: &str) -> Option<Symbols> {
    let number = |bytes: &[u8], at: usize, size: usize| Order::Little.number(bytes, at, size);
    let start = number(&image.part(0x3c, 4)?, 0, 4)?;
    let header = image.part(start, 24)?;
    header.starts_with(b"PE\0\0").then_some(())?;
    let optional_size = number(&header, 20, 2)?;
    let optional = image.part(start + 24, optional_size)?;
    let (directories_at, word) = match number(&optional, 0, 2)? {
        0x10b => (96, 4),
        0x20b => (112, 8),
        _ => return None,
    };
    let count = number(&header, 6, 2)?;
    (count <= MAX_SECTIONS).then_some(())?;
    let sections = image.part(start + 24 + optional_size, count * 40)?;
    // The place in the file of what is loaded at the address `at`.
    let place = |at: u64| -> Option<u64> {
        sections.as_chunks::<40>().0.iter().find_map(|section| {
            let (loaded, size) = (number(section, 12, 4)?, number(section, 16, 4)?);
            let below = at.checked_sub(loaded).filter(|below| *below < size)?;
            Some(number(section, 20, 4)? + below)
        })
    };
    let directory = |index: usize| {
        number(&optional, directories_at + 8 * index, 4).filter(|address| *address != 0)
    };

    let mut symbols = Symbols::default();
    if let Some(exports) = directory(0) {
        let exports = image.part(place(exports)?, 40)?;
        let count = number(&exports, 24, 4)?;
        let names = match count {
            0 => Vec::new(),
            _ => image.part(place(number(&exports, 32, 4)?)?, count * 4)?,
        };
        for address in names.as_chunks::<4>().0 {
            symbols.add_export(&image.name(place(number(address, 0, 4)?)?)?, hook);
        }
    }
    let mut library_at = directory(1);
    while let Some(at) = library_at {
        let library = image.part(place(at)?, 20)?;
        let from = number(&library, 12, 4)?;
        if from == 0 {
            break;
        }
        library_at = Some(at + 20);
        let from = image.name(place(from)?)?.to_ascii_lowercase();
        if !from.windows(2).any(|part| part == b"py") {
            continue;
        }
        let mut at = match number(&library, 0, 4)? {
            0 => number(&library, 16, 4)?,
            names => names,
        };
        loop {
            let entry = image.part(place(at)?, word)?;
            let entry = number(&entry, 0, entry.len())?;
            if entry == 0 {
                break;
            }
            // The highest bit says that the function is imported by a number.
            if entry >> (word * 8 - 1) == 0 {
                symbols.add_import(&image.name(place(entry)? + 2)?);
            }
            at += word;
        }
    }
    Some(symbols)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::PythonVersion;
    use std::io::Cursor;

    /// A file built number by number.
    struct Built {
        bytes: Vec<u8>,
        big: bool,
    }

    impl Built {
        fn new(big: bool) -> Self {
            let bytes = Vec::new();
            Self { bytes, big }
        }

        fn put(&mut self, at: usize, size: usize, number: usize) {
            let little = (number as u64).to_le_bytes();
            let mut part = little[..size].to_vec();
            if self.big {
                part.reverse();
            }
            self.write(at, &part);
        }

        fn write(&mut self, at: usize, part: &[u8]) {
            let end = at + part.len();
            self.bytes.resize(self.bytes.len().max(end), 0);
            self.bytes[at..end].copy_from_slice(part);
        }

        /// Write the names one after another and give the place of each below `at`.
        fn names(&mut self, at: usize, names: &[&str]) -> Vec<usize> {
            let mut below = 1;
            let place = |name: &&str| {
                self.write(at + below, name.as_bytes());
                self.write(at + below + name.len(), &[0]);
                below += name.len() + 1;
                below - name.len() - 1
            };
            names.iter().map(place).collect()
        }
    }

    /// The exported names, then the imported ones.
    type Names<'n> = (&'n [&'n str], &'n [&'n str]);

    fn elf_file(wide: bool, big: bool, (exports, imports): Names<'_>) -> Vec<u8> {
        let mut file = Built::new(big);
        let (word, table_at, size_at, header, symbol) = if wide {
            (8, 0x28, 0x3a, 64, 24)
        } else {
            (4, 0x20, 0x2e, 40, 16)
        };
        let [offset_at, len_at, link_at] = if wide {
            [0x18, 0x20, 0x28]
        } else {
            [0x10, 0x14, 0x18]
        };
        file.write(0, b"\x7fELF");
        file.write(4, &[1 + u8::from(wide), 1 + u8::from(big)]);
        let (sections, symbols, names) = (64, 0x100, 0x400);
        file.put(table_at, word, sections);
        file.put(size_at, 2, header);
        file.put(size_at + 2, 2, 3);
        let all = [exports, imports].concat();
        for (index, (kind, at, len, link)) in
            [(3, names, 0x200, 0), (11, symbols, all.len() * symbol, 1)]
                .iter()
                .enumerate()
        {
            // The section with the symbols is the third, and that with their names the second.
            let section = sections + (index + 1) * header;
            file.put(section + 4, 4, *kind);
            file.put(section + offset_at, word, *at);
            file.put(section + len_at, word, *len);
            file.put(section + link_at, 4, *link);
        }
        for (index, at) in file.names(names, &all).into_iter().enumerate() {
            file.put(symbols + index * symbol, 4, at);
            let section_at = if wide { 6 } else { 14 };
            let defined = usize::from(index < exports.len());
            file.put(symbols + index * symbol + section_at, 2, defined);
        }
        file.write(names + 0x200, &[0]);
        file.bytes
    }

    fn mach_o_file(wide: bool, big: bool, (exports, imports): Names<'_>) -> Vec<u8> {
        let mut file = Built::new(big);
        file.put(0, 4, if wide { 0xfeed_facf } else { 0xfeed_face });
        let (start, symbol) = if wide { (32, 16) } else { (28, 12) };
        file.put(20, 4, 16 + 24);
        file.put(start, 4, 0x19);
        file.put(start + 4, 4, 16);
        let all: Vec<String> = [exports, imports]
            .concat()
            .iter()
            .map(|n| format!("_{n}"))
            .collect();
        // A symbol for debuggers and a local one with the name of a function of Python.
        let all = [all, vec!["_PyModule_Create2".to_owned(); 2]].concat();
        let all: Vec<&str> = all.iter().map(String::as_str).collect();
        let (symbols, names) = (0x100, 0x400);
        for (index, number) in [2, 24, symbols, all.len(), names, 0x200]
            .into_iter()
            .enumerate()
        {
            file.put(start + 16 + index * 4, 4, number);
        }
        for (index, at) in file.names(names, &all).into_iter().enumerate() {
            file.put(symbols + index * symbol, 4, at);
            let imported = all.len() - 2;
            let kind = match index {
                _ if index < exports.len() => 0x0f,
                _ if index < imported => 0x01,
                _ if index == imported => 0x24,
                _ => 0x00,
            };
            file.write(symbols + index * symbol + 4, &[kind]);
        }
        file.write(names + 0x200, &[0]);
        file.bytes
    }

    fn universal_file(wide: bool, files: &[Vec<u8>]) -> Vec<u8> {
        let mut file = Built::new(true);
        file.put(0, 4, if wide { 0xcafe_babf } else { 0xcafe_babe });
        file.put(4, 4, files.len());
        let (size, word) = if wide { (32, 8) } else { (20, 4) };
        for (index, part) in files.iter().enumerate() {
            let at = 0x1000 * (index + 1);
            file.put(8 + index * size + 8, word, at);
            file.write(at, part);
        }
        file.bytes
    }

    fn pe_file(wide: bool, (exports, imports): Names<'_>) -> Vec<u8> {
        let mut file = Built::new(false);
        file.write(0, b"MZ");
        let (start, directories, word) = if wide { (0x80, 112, 8) } else { (0x80, 96, 4) };
        file.put(0x3c, 4, start);
        file.write(start, b"PE\0\0");
        file.put(start + 6, 2, 2);
        let optional_size = directories + 16;
        file.put(start + 20, 2, optional_size);
        let optional = start + 24;
        file.put(optional, 2, if wide { 0x20b } else { 0x10b });
        let (loaded, raw) = (0x3000, 0x400);
        for (section, at) in [(0, 0x1000), (1, loaded)] {
            let header = optional + optional_size + section * 40;
            file.put(header + 12, 4, at);
            file.put(header + 16, 4, 0x1000);
            file.put(header + 20, 4, raw);
        }
        if !exports.is_empty() {
            file.put(optional + directories, 4, loaded);
            file.put(raw + 24, 4, exports.len());
            file.put(raw + 32, 4, loaded + 0x40);
            for (index, at) in file.names(raw + 0x100, exports).into_iter().enumerate() {
                file.put(raw + 0x40 + index * 4, 4, loaded + 0x100 + at);
            }
        }
        file.put(optional + directories + 8, 4, loaded + 0x200);
        let libraries = file.names(
            raw + 0x300,
            &["KERNEL32.dll", "python314.dll", "python3.dll"],
        );
        for (index, name) in libraries.iter().enumerate() {
            let library = raw + 0x200 + index * 20;
            // The last has its names in the table of addresses alone.
            file.put(library + if index == 2 { 16 } else { 0 }, 4, loaded + 0x400);
            file.put(library + 12, 4, loaded + 0x300 + name);
        }
        // The names have two bytes with a hint before them, and one function has no name.
        file.put(raw + 0x400, word, 1 << (word * 8 - 1) | 7);
        for (index, at) in file.names(raw + 0x600, imports).into_iter().enumerate() {
            file.put(
                raw + 0x400 + (index + 1) * word,
                word,
                loaded + 0x600 + at - 2,
            );
        }
        file.write(raw + 0x1000, &[0]);
        file.bytes
    }

    fn init(file: &[u8], name: &str) -> Option<Option<ModuleInit>> {
        let mut image = Image::new(Cursor::new(file), file.len() as u64);
        Symbols::of(&mut image, name).map(Symbols::init)
    }

    /// The same names in every format.
    fn files(names: Names<'_>) -> Vec<Vec<u8>> {
        let both = [false, true];
        let each = |file: fn(bool, bool, Names<'_>) -> Vec<u8>| {
            both.map(|wide| both.map(|big| file(wide, big, names)))
                .concat()
        };
        let mach_o = each(mach_o_file);
        let universal = both.map(|wide| universal_file(wide, &mach_o[..2])).to_vec();
        let pe = both.map(|wide| pe_file(wide, names)).to_vec();
        [each(elf_file), mach_o, universal, pe].concat()
    }

    #[test]
    fn symbols_say_how_a_module_is_initialized() {
        use ModuleInit::{MultiPhase, SinglePhase, Unknown};
        let cases: [(&str, Names<'_>, Option<ModuleInit>); 11] = [
            (
                "x",
                (&["PyInit_x"], &["PyModuleDef_Init"]),
                Some(MultiPhase),
            ),
            (
                "x",
                (&["PyInit_x"], &["free", "PyModule_Create2"]),
                Some(SinglePhase),
            ),
            (
                "x",
                (&["PyInit_x"], &["PyModule_Create2", "PyModuleDef_Init"]),
                Some(MultiPhase),
            ),
            ("x", (&["PyInit_x"], &["PyCapsule_Import"]), Some(Unknown)),
            (
                "x",
                (&["PyModExport_x"], &["PyModule_Create2"]),
                Some(MultiPhase),
            ),
            // Python 3.14 calls `PyInit_x` of this one.
            (
                "x",
                (&["PyModExport_x", "PyInit_x"], &["PyModule_Create2"]),
                Some(SinglePhase),
            ),
            ("x", (&["PyInit_xy", "PyInit"], &["PyModuleDef_Init"]), None),
            ("x", (&[], &["PyModuleDef_Init", "PyInit_x"]), None),
            (
                "a-b",
                (&["PyInit_a_b"], &["PyModuleDef_Init"]),
                Some(MultiPhase),
            ),
            (
                "é",
                (&["PyInitU_9ca"], &["PyModule_Create2"]),
                Some(SinglePhase),
            ),
            // The hook of another module.
            ("ø", (&["PyInitU_9ca"], &["PyModuleDef_Init"]), None),
        ];
        for (name, names, expected) in cases {
            for (format, file) in files(names).iter().enumerate() {
                assert_eq!(
                    init(file, name),
                    Some(expected),
                    "{name} {names:?} {format}"
                );
            }
        }
    }

    #[test]
    fn a_hook_ends_in_the_whole_name() {
        for (name, end) in [
            ("a-b", "_a_b"),
            ("ø", "U_pda"),
            ("größe", "U_gre_6ka8i"),
            ("a-é", "U_a__cja"),
            ("Ünï_x", "U_n_x_ska0h"),
            ("été", "U_t_9fab"),
            ("𝒳𝒴𝒳", "U_t31hac"),
            ("ab𝒳", "U_ab_ys70a"),
        ] {
            assert_eq!(hook_end(name), end, "{name}");
        }
    }

    #[test]
    fn a_universal_file_has_the_class_its_files_share() {
        let file = |symbol: &str| mach_o_file(true, false, (&["PyInit_x"], &[symbol]));
        let (multi, single) = (file("PyModuleDef_Init"), file("PyModule_Create2"));
        let both = |files: &[Vec<u8>]| init(&universal_file(false, files), "x");
        assert_eq!(both(&[multi.clone(), single.clone()]), None);
        assert_eq!(
            both(&[single.clone(), single]),
            Some(Some(ModuleInit::SinglePhase))
        );
        assert_eq!(both(&[multi, elf_file(true, false, (&[], &[]))]), None);
        assert_eq!(both(&[]), None);
    }

    #[test]
    fn a_damaged_file_is_read_to_an_end() {
        for file in files((&["PyInit_x"], &["PyModule_Create2"])) {
            for len in 0..file.len().min(0x500) {
                init(&file[..len], "x");
            }
            let mut damaged = file.clone();
            for at in 0..file.len().min(0x900) {
                for byte in [0, 1, 2, 0x7f, 0xff] {
                    damaged[at] = byte;
                    init(&damaged, "x");
                }
                damaged[at] = file[at];
            }
        }
        for text in [&b"INPUT(libx.so)"[..], b"MZ", b"\x7fELF", b""] {
            assert_eq!(init(text, "x"), None);
        }
    }

    #[test]
    fn a_table_without_an_end_is_not_read_without_one() {
        let mut file = pe_file(true, (&["PyInit_x"], &["PyModule_Create2"]));
        // The section goes on for 40 MB, with a function imported by its number in each entry.
        let len: u32 = 40 << 20;
        let size_at = 0x80 + 24 + 128 + 40 + 16;
        file[size_at..size_at + 4].copy_from_slice(&len.to_le_bytes());
        file.truncate(0x800);
        file.extend((1u64 << 63).to_le_bytes().repeat(len as usize / 8));
        assert_eq!(init(&file, "x"), None);
    }

    #[test]
    fn a_file_without_its_symbol_table_is_unknown() {
        let names: Names<'_> = (&["PyInit_x"], &["PyModuleDef_Init"]);
        for wide in [false, true] {
            // The place and the count of the section headers.
            let mut elf = elf_file(wide, false, names);
            let (table_at, count_at) = if wide { (0x28, 0x3c) } else { (0x20, 0x30) };
            elf[table_at..table_at + 4].fill(0);
            elf[count_at..count_at + 2].fill(0);
            assert_eq!(init(&elf, "x"), None);
            // The kind of the second command.
            let mut mach_o = mach_o_file(wide, false, names);
            mach_o[if wide { 32 } else { 28 } + 16] = 0x1b;
            assert_eq!(init(&mach_o, "x"), None);
        }
    }

    #[test]
    fn a_damaged_file_costs_no_more_than_its_length() {
        // As many symbols as fit share one name that does not end.
        let mut elf = Built::new(false);
        elf.bytes = elf_file(true, false, (&["PyInit_x"], &["PyModuleDef_Init"]));
        let (names, symbols) = (8 << 20, 24 << 20);
        for (section, len, byte) in [(1, names, b'P'), (2, symbols, 0)] {
            elf.put(64 + section * 64 + 0x18, 8, elf.bytes.len());
            elf.put(64 + section * 64 + 0x20, 8, len);
            elf.bytes.extend(std::iter::repeat_n(byte, len));
        }
        assert_eq!(init(&elf.bytes, "x"), Some(None));

        let mut pe = pe_file(true, (&["PyInit_x"], &[]));
        assert_eq!(init(&pe, "x"), Some(Some(ModuleInit::Unknown)));
        pe[0x80 + 6] = 97;
        assert_eq!(init(&pe, "x"), None);
    }

    #[test]
    fn modules_are_named_by_their_place() {
        let dir = std::env::temp_dir().join(format!("heki_native_{}", std::process::id()));
        let multi = |name: &str| elf_file(true, false, (&[name], &["PyModuleDef_Init"]));
        let write = |path: &str, bytes: &[u8]| {
            let path = dir.join(path);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, bytes).unwrap();
        };
        write(
            "one/pkg/__init__.cpython-314-x86_64-linux-gnu.so",
            &multi("PyInit_pkg"),
        );
        write("one/pkg/sub/fast.abi3.so", &multi("PyInit_fast"));
        write("one/pkg/libz.so", &multi("inflate"));
        write("one/pkg/broken.pyd", b"MZ");
        write("one/pkg/fast.so.1", &multi("PyInit_fast"));
        write("one/pkg/.so", &multi("PyInit_"));
        write("one/pkg/data.txt", b"");
        write("one/pkg/__pycache__/x.so", b"");
        write("one/pkg.libs/x.so", &multi("PyInit_x"));
        write("one/pkg/lib.dylib", &multi("PyInit_lib"));
        write("two/top.cpython-312-darwin.so", &multi("PyInit_top"));
        write("two/top.cpython-314t-darwin.so", &multi("PyInit_top"));
        write("two/__init__.abi3.so", &multi("PyInit___init__"));
        std::fs::create_dir_all(dir.join("one/pkg/folder.so")).unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink("..", dir.join("one/pkg/up")).unwrap();
        let roots = ["one", "two", "missing"].map(|root| Root {
            path: dir.join(root),
            pth: None,
        });
        let found = native_extensions(&roots);
        let named: Vec<(&str, ModuleInit)> = (found.iter())
            .map(|found| (found.module.as_str(), found.init))
            .collect();
        let expected = [
            ("pkg", ModuleInit::MultiPhase),
            ("pkg.broken", ModuleInit::Unknown),
            ("pkg.sub.fast", ModuleInit::MultiPhase),
            ("__init__", ModuleInit::MultiPhase),
            ("top", ModuleInit::MultiPhase),
            ("top", ModuleInit::MultiPhase),
        ];
        assert_eq!(named, expected);

        let of = |python: PythonBuild| native_extensions_for(&roots, python);
        let py314 = PythonBuild::from(PythonVersion::PY314);
        let but = |left_out: &[usize]| -> Vec<NativeExtension> {
            let kept = (found.iter().enumerate()).filter(|(at, _)| !left_out.contains(at));
            kept.map(|(_, found)| found.clone()).collect()
        };
        assert_eq!(of(py314), but(&[4]));
        let with_gil = PythonBuild {
            free_threaded: Some(false),
            ..py314
        };
        assert_eq!(of(with_gil), but(&[4, 5]));
        assert_eq!(of(PythonVersion::PY312.into()), but(&[0, 5]));

        #[derive(Debug, PartialEq, Serialize, Deserialize)]
        struct Saved {
            found: Vec<NativeExtension>,
        }
        let saved = Saved { found };
        let text = toml::to_string(&saved).unwrap();
        assert_eq!(toml::from_str::<Saved>(&text).unwrap(), saved, "{text}");
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
