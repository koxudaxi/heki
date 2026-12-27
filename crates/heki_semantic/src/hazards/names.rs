//! The names of the standard library that
//! [`SemanticModel::module_hazards`](crate::SemanticModel::module_hazards) looks for, and nothing of
//! any other library.

use super::ModuleHazardFlags as Flags;

/// When the use of a name counts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Counts {
    /// It is called, or handed to other code that may call it.
    Used,
    /// As [`Self::Used`], but not where the call says by literals which name it takes.
    Unnamed,
    /// What it holds is changed, or it is given another value. The names below it are its methods.
    Changed,
}

/// A name of the standard library. The last part of a dotted name may end with `*`: every name
/// there that starts so ([`leads_to`]), after the names listed above it.
pub(super) type Name = (&'static str, Counts, Flags);

const DOC: Flags = Flags::INTROSPECTS_SOURCE_OR_DOC;
const PROCESS: Flags = Flags::MUTATES_PROCESS_STATE;
const SYS: Flags = Flags::MUTATES_SYS_STATE;
const IMPORT: Flags = Flags::USES_DYNAMIC_IMPORT;
const DYNAMIC: Flags = Flags::USES_DYNAMIC_ATTR_OR_GLOBALS;
const VARIES: Flags = Flags::USES_NON_DETERMINISTIC_CALLS;
const PATCHES: Flags = Flags::PATCHES_OBJECTS;

/// What a name holds that other code reaches through a module, and no name of [`NAMES`] tells: any
/// object, and a list, a mapping or a set that the module makes. What either holds is an object, or
/// a method of [`CHANGES`].
pub(super) const OBJECT: &str = "<object>";
pub(super) const CONTAINER: &str = "<container>";
pub(super) const CHANGE: &str = "<change>";

#[rustfmt::skip]
pub(super) const NAMES: &[Name] = &[
    ("builtins.__import__", Counts::Used, IMPORT),
    ("builtins.delattr", Counts::Used, DYNAMIC),
    ("builtins.eval", Counts::Used, DYNAMIC),
    ("builtins.exec", Counts::Used, DYNAMIC),
    ("builtins.getattr", Counts::Unnamed, DYNAMIC),
    ("builtins.globals", Counts::Used, DYNAMIC),
    ("builtins.locals", Counts::Used, DYNAMIC),
    // One of `CHANGERS`: what it is called with tells.
    ("builtins.next", Counts::Used, Flags(0)),
    ("builtins.setattr", Counts::Used, DYNAMIC),
    ("builtins.vars", Counts::Used, DYNAMIC),
    ("operator.attrgetter", Counts::Unnamed, DYNAMIC),
    ("operator.methodcaller", Counts::Unnamed, DYNAMIC),

    ("importlib.__import__", Counts::Used, IMPORT),
    ("importlib.import_module", Counts::Unnamed, IMPORT),
    ("importlib.reload", Counts::Used, IMPORT),
    ("importlib.machinery.SourceFileLoader", Counts::Used, IMPORT),
    ("importlib.metadata.entry_points", Counts::Used, IMPORT),
    ("importlib.util.spec_from_file_location", Counts::Used, IMPORT),
    ("importlib.util.spec_from_loader", Counts::Used, IMPORT),
    ("pkgutil.resolve_name", Counts::Used, IMPORT),
    ("pkgutil.walk_packages", Counts::Used, IMPORT),
    ("pydoc.locate", Counts::Used, IMPORT),
    ("runpy.run_module", Counts::Used, IMPORT),
    ("runpy.run_path", Counts::Used, IMPORT),

    ("doctest.*", Counts::Used, DOC),
    ("inspect.findsource", Counts::Used, DOC),
    ("inspect.getcomments", Counts::Used, DOC),
    ("inspect.getdoc", Counts::Used, DOC),
    ("inspect.getframeinfo", Counts::Used, DOC),
    ("inspect.getinnerframes", Counts::Used, DOC),
    ("inspect.getouterframes", Counts::Used, DOC),
    ("inspect.getsource", Counts::Used, DOC),
    ("inspect.getsourcelines", Counts::Used, DOC),
    ("inspect.stack", Counts::Used, DOC),
    ("inspect.trace", Counts::Used, DOC),
    ("linecache.*", Counts::Used, DOC),
    ("pydoc.getdoc", Counts::Used, DOC),
    ("pydoc.render_doc", Counts::Used, DOC),

    ("asyncio.set_event_loop", Counts::Used, PROCESS),
    ("asyncio.set_event_loop_policy", Counts::Used, PROCESS),
    ("contextlib.chdir", Counts::Used, PROCESS),
    ("faulthandler.disable", Counts::Used, PROCESS),
    ("faulthandler.dump_traceback_later", Counts::Used, PROCESS),
    ("faulthandler.enable", Counts::Used, PROCESS),
    ("faulthandler.register", Counts::Used, PROCESS),
    ("faulthandler.unregister", Counts::Used, PROCESS),
    ("gc.disable", Counts::Used, PROCESS),
    ("gc.enable", Counts::Used, PROCESS),
    ("gc.freeze", Counts::Used, PROCESS),
    ("gc.set_debug", Counts::Used, PROCESS),
    ("gc.set_threshold", Counts::Used, PROCESS),
    ("gc.unfreeze", Counts::Used, PROCESS),
    ("locale.setlocale", Counts::Used, PROCESS),
    ("os.chdir", Counts::Used, PROCESS),
    ("os.chroot", Counts::Used, PROCESS),
    ("os.environ", Counts::Changed, PROCESS),
    ("os.environ.*", Counts::Used, PROCESS),
    ("os.environb", Counts::Changed, PROCESS),
    ("os.environb.*", Counts::Used, PROCESS),
    ("os.fchdir", Counts::Used, PROCESS),
    ("os.putenv", Counts::Used, PROCESS),
    ("os.umask", Counts::Used, PROCESS),
    ("os.unsetenv", Counts::Used, PROCESS),
    ("signal.alarm", Counts::Used, PROCESS),
    ("signal.pthread_sigmask", Counts::Used, PROCESS),
    ("signal.set_wakeup_fd", Counts::Used, PROCESS),
    ("signal.setitimer", Counts::Used, PROCESS),
    ("signal.signal", Counts::Used, PROCESS),
    ("time.tzset", Counts::Used, PROCESS),
    ("tracemalloc.clear_traces", Counts::Used, PROCESS),
    ("tracemalloc.start", Counts::Used, PROCESS),
    ("tracemalloc.stop", Counts::Used, PROCESS),

    ("unittest.mock.patch", Counts::Used, PATCHES),
    ("unittest.mock.patch.*", Counts::Used, PATCHES),

    ("contextlib.redirect_stderr", Counts::Used, SYS),
    ("contextlib.redirect_stdout", Counts::Used, SYS),
    ("site.addsitedir", Counts::Used, SYS),
    ("sys.addaudithook", Counts::Used, SYS),
    ("sys.argv", Counts::Changed, SYS),
    ("sys.argv.*", Counts::Used, SYS),
    ("sys.meta_path", Counts::Changed, SYS),
    ("sys.meta_path.*", Counts::Used, SYS),
    ("sys.modules", Counts::Changed, SYS),
    ("sys.modules.*", Counts::Used, SYS),
    ("sys.monitoring.*", Counts::Used, SYS),
    ("sys.path", Counts::Changed, SYS),
    ("sys.path.*", Counts::Used, SYS),
    ("sys.path_hooks", Counts::Changed, SYS),
    ("sys.path_hooks.*", Counts::Used, SYS),
    ("sys.path_importer_cache", Counts::Changed, SYS),
    ("sys.path_importer_cache.*", Counts::Used, SYS),
    ("sys.setprofile", Counts::Used, SYS),
    ("sys.setrecursionlimit", Counts::Used, SYS),
    ("sys.setswitchinterval", Counts::Used, SYS),
    ("sys.settrace", Counts::Used, SYS),

    ("asyncio.create_subprocess_exec", Counts::Used, VARIES),
    ("asyncio.create_subprocess_shell", Counts::Used, VARIES),
    ("asyncio.open_connection", Counts::Used, VARIES),
    ("datetime.date.today", Counts::Used, VARIES),
    ("datetime.datetime.now", Counts::Used, VARIES),
    ("datetime.datetime.today", Counts::Used, VARIES),
    ("datetime.datetime.utcnow", Counts::Used, VARIES),
    ("http.client.HTTPConnection", Counts::Used, VARIES),
    ("http.client.HTTPSConnection", Counts::Used, VARIES),
    ("os.exec*", Counts::Used, VARIES),
    ("os.fork*", Counts::Used, VARIES),
    ("os.getrandom", Counts::Used, VARIES),
    ("os.popen", Counts::Used, VARIES),
    ("os.posix_spawn*", Counts::Used, VARIES),
    ("os.spawn*", Counts::Used, VARIES),
    ("os.system", Counts::Used, VARIES),
    ("os.urandom", Counts::Used, VARIES),
    ("random.*", Counts::Used, VARIES),
    ("secrets.*", Counts::Used, VARIES),
    ("socket.*", Counts::Used, VARIES),
    ("subprocess.*", Counts::Used, VARIES),
    ("time.asctime", Counts::Used, VARIES),
    ("time.ctime", Counts::Used, VARIES),
    ("time.gmtime", Counts::Used, VARIES),
    ("time.localtime", Counts::Used, VARIES),
    ("time.monotonic*", Counts::Used, VARIES),
    ("time.perf_counter*", Counts::Used, VARIES),
    ("time.process_time*", Counts::Used, VARIES),
    ("time.strftime", Counts::Used, VARIES),
    ("time.thread_time*", Counts::Used, VARIES),
    ("time.time", Counts::Used, VARIES),
    ("time.time_ns", Counts::Used, VARIES),
    ("urllib.request.urlopen", Counts::Used, VARIES),
    ("urllib.request.urlretrieve", Counts::Used, VARIES),
    ("uuid.getnode", Counts::Used, VARIES),
    ("uuid.uuid1", Counts::Used, VARIES),
    ("uuid.uuid4", Counts::Used, VARIES),
    ("uuid.uuid6", Counts::Used, VARIES),
    ("uuid.uuid7", Counts::Used, VARIES),
    ("uuid.uuid8", Counts::Used, VARIES),
];

/// The names a `*` of [`NAMES`] leaves out: exceptions, and what a call returned.
const RESULTS: [&str; 8] = [
    "CalledProcessError",
    "CompletedProcess",
    "SubprocessError",
    "TimeoutExpired",
    "error",
    "gaierror",
    "herror",
    "timeout",
];

/// The attributes that give a docstring, a line number, or a namespace, of whatever object.
pub(super) const ATTRIBUTES: [(&str, Flags); 16] = [
    ("__doc__", DOC),
    ("co_firstlineno", DOC),
    ("co_lines", DOC),
    ("co_linetable", DOC),
    ("co_lnotab", DOC),
    ("co_positions", DOC),
    ("f_lineno", DOC),
    ("tb_lineno", DOC),
    ("__delattr__", DYNAMIC),
    ("__dict__", DYNAMIC),
    ("__getattribute__", DYNAMIC),
    ("__globals__", DYNAMIC),
    ("__setattr__", DYNAMIC),
    ("f_builtins", DYNAMIC),
    ("f_globals", DYNAMIC),
    ("f_locals", DYNAMIC),
];

/// The methods of a list or a mapping that change nothing.
const LOOKS: [&str; 11] = [
    "__contains__",
    "__getitem__",
    "__iter__",
    "__len__",
    "copy",
    "count",
    "get",
    "index",
    "items",
    "keys",
    "values",
];

/// The methods that change a list, a mapping or a set.
pub(super) const CHANGES: [&str; 30] = [
    "__delitem__",
    "__iadd__",
    "__iand__",
    "__imul__",
    "__ior__",
    "__isub__",
    "__ixor__",
    "__setitem__",
    "add",
    "append",
    "appendleft",
    "clear",
    "difference_update",
    "discard",
    "extend",
    "extendleft",
    "insert",
    "intersection_update",
    "move_to_end",
    "pop",
    "popitem",
    "popleft",
    "remove",
    "reverse",
    "rotate",
    "setdefault",
    "sort",
    "subtract",
    "symmetric_difference_update",
    "update",
];

/// The builtins that change their first argument, or give its namespace.
pub(super) const CHANGERS: [&str; 4] = [
    "builtins.delattr",
    "builtins.next",
    "builtins.setattr",
    "builtins.vars",
];

/// The functions that make a list, a mapping or a set, by the last part of their names.
pub(super) const MAKERS: [&str; 8] = [
    "Counter",
    "OrderedDict",
    "bytearray",
    "defaultdict",
    "deque",
    "dict",
    "list",
    "set",
];

/// The builtins that keep nothing of their positional arguments and change nothing in them.
pub(super) const READERS: [&str; 17] = [
    "all",
    "any",
    "bool",
    "dict",
    "frozenset",
    "hasattr",
    "id",
    "isinstance",
    "issubclass",
    "len",
    "list",
    "print",
    "repr",
    "set",
    "sorted",
    "str",
    "tuple",
];

/// The module, or the part of a name, that `name` is at the start of the names of [`NAMES`].
pub(super) fn root(name: &str) -> Option<&'static str> {
    let starts = |known: &'static str| known.strip_prefix(name).is_some_and(|r| r.starts_with('.'));
    let (known, ..) = NAMES.iter().find(|(known, ..)| starts(known))?;
    known.get(..name.len())
}

/// The part of a name of [`NAMES`], or the whole of it, that `attribute` of `place` is; `None` for
/// what leads to none of them.
pub(super) fn leads_to(place: &str, attribute: &str) -> Option<&'static str> {
    NAMES.iter().find_map(|(name, ..)| {
        let below = name.strip_prefix(place)?.strip_prefix('.')?;
        let next = below.split('.').next()?;
        let is = match next.strip_suffix('*') {
            Some(start) => attribute.starts_with(start) && acts(attribute),
            None => next == attribute,
        };
        is.then(|| name.get(..place.len() + 1 + next.len()))?
    })
}

/// Whether a name of a module or a method that does something is no constant (`socket.AF_INET`)
/// and none of [`RESULTS`] and [`LOOKS`].
fn acts(attribute: &str) -> bool {
    let known = RESULTS.contains(&attribute) || LOOKS.contains(&attribute);
    attribute.contains(|c: char| c.is_ascii_lowercase()) && !known
}

/// The entry of [`NAMES`] for a place [`leads_to`] or [`root`] gave, `None` for a part of a name.
pub(super) fn entry(place: &str) -> Option<&'static Name> {
    NAMES.iter().find(|(name, ..)| *name == place)
}

/// The flags of the names below the module or class `place`.
pub(super) fn flags_below(place: &str) -> Flags {
    let below = |name: &str| name.strip_prefix(place).is_some_and(|r| r.starts_with('.'));
    (NAMES.iter())
        .filter(|(name, ..)| below(name))
        .fold(Flags::default(), |all, (_, _, flags)| all | *flags)
}

/// The places a name taken from an unknown module may be: a module of [`NAMES`] of that name, or
/// one of the names there that ends with it.
pub(super) fn spelled(name: &str) -> impl Iterator<Item = &'static str> {
    let ends = |known: &str| known.rsplit('.').next() == Some(name);
    let named = NAMES
        .iter()
        .map(|(known, ..)| *known)
        .filter(move |k| ends(k));
    root(name).into_iter().chain(named)
}
