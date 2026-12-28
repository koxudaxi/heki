# Async and Execution Effects

heki finds blocking calls in async code, database queries and clients in loops, and lock and task hazards, keeps scopes free of an effect with `effect-boundaries`, and reports functions that gained an effect with `heki snapshot`.

An effect is what a call does besides returning a value: it waits on the network, sends a query, takes a lock, writes a field. heki follows effects through helper calls and across files, so a report names the function that does the work and the chain of calls that leads to it. [Rules](rules/index.md) has one page per rule, and [Contracts](contracts/index.md) has every contract key.

## 🔍 What runs without configuration

Three rules are exact and run by default, and two more are exact by default and are described with the problems they belong to. Their reports show the call chain, and an error fails `heki check`.

| Rule | Reports | Tier |
| --- | --- | --- |
| [`EFF101`](rules/async-blocking-call.md) | a call in an `async def` that always runs a network, database, subprocess, or sleep call that waits on the event loop, however many helpers below | exact, default |
| [`EFF102`](rules/loop-unpooled-client.md) | a loop over data whose every iteration makes an HTTP, database, or RPC client, or a sessionless request | exact, default |
| [`EFF103`](rules/loop-db-query.md) | a loop whose every iteration sends a database statement | exact, default |

`EFF102` and `EFF103` also have heuristic reports, where a premise of the claim is open (a loop that can make a client or run a query on every iteration). They appear with `--heuristic`.

`EFF103`, and the opt-in [`EFF126`](rules/relation-query-per-row.md) with it, leave out database migrations, which run once per database: the loops of functions named `upgrade` or `downgrade` and of files under `migrations/` or `alembic/`. Tier: unchanged, `EFF126` has heuristic reports only.

A loop over data steps through items. A retry or a poll is not one, so it is reported by neither rule: a loop over a small constant range or a target named like `attempt`, a `while` loop or a `for` loop that never reads its target in which every iteration sleeps or waits with a timeout, and such a loop in which every iteration that goes round enters an `except` clause of its body (`while True: try: ... except Conflict: continue`, then `return`), since it repeats only after a statement raised. A test for `None` of a call whose every project function returns `None` only from one of its own `except` clauses counts as such a clause (`if (client := next_attempt()) is None: continue`), also of the `await` of a coroutine function's call (`if (client := await next_attempt()) is None: continue`). A `for` loop that reads its target steps through items, also when it sleeps per item. A `finally` body or a `with` exit around the loop that a `return` in the loop runs on its way out runs once, not on every iteration. [`EFF102`](rules/loop-unpooled-client.md) lists every shape. Tier: exact, default, for both rules.

A loop whose size the code fixes at 16 or fewer is not a loop over data either: a small display, also through a module constant nothing grows or a tuple a class body binds without an annotation that no code of the project stores through the class, an instance or a subclass (`for t in self.TABLES`), a constant `range`, or a slice with a constant bound. [`EFF102`](rules/loop-unpooled-client.md) lists the shapes.

A client or a query under a cache that keeps it runs once per key, so a loop that calls it with the same key is not reported. Only a cache heki can prove counts: a function decorated with `functools.cache` or `functools.lru_cache(maxsize=None)`, a function without parameters under `functools.lru_cache` of any size above 0, since it has one key, and a dict held by an attribute or a module global that the function looks the key up in (`key in d`, `key not in d`, `d.get(key) is None`, or `except KeyError:` around a `try` that only reads `d[key]`) and stores the made object under on a miss (`d[key] = v`, or `d.setdefault(key, v)` after an `in` test). A bounded `lru_cache` (the bare decorator keeps 128) on a function with parameters may evict the entry before its key comes again and stays reported. A loop that invalidates the entry runs the call again in each iteration and keeps the report: `cache_clear()` on the function, the dict emptied, rebound, or given `None` under a key, an item popped or deleted, also in a wrapper the loop calls. A forced call that resets what a callee keeps through a project helper (`if force: self._reset_inner()`) runs it again on each call in the same way, and a global of another module with the same name is another global. A lazy initialization in an `except AttributeError:` clause counts the same way: only when the `try` body can raise `AttributeError` from reading the attribute alone (`try: self._x.ping(); return self._x` stays reported). This only removes heuristic reports: an exact `EFF102` or `EFF103` report does not change. [`EFF102`](rules/loop-unpooled-client.md) lists the shapes.

A loop that calls a project helper resetting what a lazy initialization keeps on the same object or global (`self._drop()` before `self.conn()`, or before the loop's own `if self._conn is None:`) makes the client or runs the query again in each iteration, as a reset written in the loop does (one followed by `break`, `return`, or `raise` leaves the loop and does not count, also inside a `with` block when nothing between them can raise, and one on the other arm of a test of a parameter than the lookup never runs in its iteration), also through a bound method or a `functools.partial` object holding the object, and a method that sets the attribute to `None` right before its own test makes it on every call. A `functools.cached_property`, or an attribute a `hasattr` test keeps, is reset only by deleting it: `None` stored in it stays there. [`EFF102`](rules/loop-unpooled-client.md) lists the shapes.

A dotted `attrgetter` follows a cached property through plain fields. For example, in
`map(attrgetter("inner.client"), rows)`, a cached `client` on the `inner` object each row
holds runs once per instance. If `inner` is itself a property, each read can give a new
object, so `EFF102` and `EFF103` can still report the loop.

`EFF103` knows Django's model managers from the ecosystem catalog. `Model.objects`, read on a model class or on `cls`, is the `Manager` Django adds, or the manager the model's body declares (`objects = StreamManager()`, a project subclass of `models.Manager`). Its query methods (`get`, `count`, `create`, `get_or_create`, `update`, ...) send a statement on every call, so calling one per item of a loop over data is an exact, default `EFF103` report; `filter`, `exclude`, and `all` only build a `QuerySet`. A method the manager adds is followed as project code. Some managers keep the report heuristic (with `--heuristic`) or unknown:

- a manager that binds a name its query methods use (`get_queryset`, `_queryset_class`, `__init__`) runs its own code under them: heuristic. So is a model's default `objects` while the project defines such a manager, since heki takes a `Manager` to be possibly an instance of any project subclass;
- a project `QuerySet` subclass (`models.QuerySet` is the catalog's `QuerySet`) that binds a name a query method looks up on the queryset (`get`'s `filter` and `_fetch_all`, `acount`'s `count`) runs its own code under that method: a call of it on a `QuerySet` is heuristic, since heki takes a `QuerySet` to be possibly an instance of any project subclass. A subclass that only adds methods keeps every row, on its own instances too;
- `create` and `acreate` save a new instance of the model: while a project model binds `save` (or a method `save` reaches, `save_base`, `_save_table`, ...) otherwise than as a method calling `super().save(...)` on every path, they are heuristic. `get_or_create` and `update_or_create` query by `get` first on every call, and `QuerySet.delete` never calls the model's `delete`, so a model's overrides leave them exact;
- a related manager (`question.choice_set`, the `related_name` of a foreign key, a many-to-many field read on an instance) is of a class Django makes from the related model's own manager, and answers from what `prefetch_related()` loaded: heuristic;
- a manager `from_queryset()` or `as_manager()` builds and one of a class outside the project are unknown: they add no effect.

`EFF109` (a lock taken again while it is held) is under [Exclusive use and lock safety](#a-lock-taken-again-while-it-is-held), and `EFF116` (a generator that nothing iterates) is on [State Ownership and Mutation](ownership.md#a-generator-that-is-never-iterated). Both are exact and run by default.

Two heuristic rules about locks and cancellation are opt-in, because they can be wrong about the code: name them in `extend-select` to run them. `EFF117` is under [Exclusive use and lock safety](#exclusive-use-and-lock-safety), and `EFF118` under [Resource and cancellation lifetimes](#resource-and-cancellation-lifetimes).

The knowledge base names the calls that wait. Besides `requests` and `httpx.Client`, it lists the synchronous clients of Xinference (`xinference_client.RESTfulClient` and the handles of its models) and of Supabase and PostgREST (`supabase.Client`, `postgrest.SyncPostgrestClient`): building a table query, including through `.not_`, sends nothing, and `execute()` waits for the server, so `EFF101` and `EFF103` report it there. With `--heuristic`, `EFF101` also reports a loop over `watchfiles.watch(...)` and a call of `watchfiles.run_process(...)`, which wait for file changes, and a call of `model2vec.StaticModel.from_pretrained(...)`, which downloads the model unless a folder has the name; `watchfiles.awatch` and `watchfiles.arun_process` wait on a worker thread and are not reported. An `httpx.Client` built with `httpx.WSGITransport`, `httpx.ASGITransport` or `httpx.MockTransport` hands the request to code in the process and is not reported as a network wait (the handler may itself wait; heki does not look); with a `proxy` argument HTTPX uses a proxy transport instead and the client is reported again; one built with another transport or with `mounts`, or one that may be an instance of a project subclass binding `__init__`, the request method or a method it runs through (`request`, `send`), or built with a transport through the constructor such a subclass inherits, is reported only as heuristic, and so is a `requests.Session` that may be an instance of a subclass overriding `request` or `send` or having an adapter mounted that heki does not establish as a `requests.adapters.HTTPAdapter` (a parameter annotated `HTTPAdapter` may hold a subclass). Tier: exact, default ([`EFF101`](rules/async-blocking-call.md), [`EFF103`](rules/loop-db-query.md)).

`socket.getaddrinfo(None, 8080)` is not reported (nor is a port given as a digit string or `None`): with no host the call builds the wildcard or loopback address (`AI_PASSIVE` or not) without a resolver. A service name such as `getaddrinfo(None, "http")`, or a port heki cannot read, is still reported, because a service name can be a network lookup (NIS, LDAP). A host that may be a name (`getaddrinfo(name, 80)`) is a heuristic report, a constant name (`"example.com"`) an exact one. `proc.communicate(timeout=0)` is a heuristic report, not an exact one: a default `heki check` withholds heuristic reports, so it appears only with `--heuristic` or an explicit rule selection. The reason is that CPython's `Popen._communicate` calls `self.stdin.flush()` before it checks the deadline on POSIX, so the call can still block while the child's stdin pipe holds buffered data, and heki keeps no fact about a pipe. `communicate()` and `communicate(timeout=5)` stay exact. Tier: exact for those two, heuristic for the zero timeout ([`EFF101`](rules/async-blocking-call.md)).

`proc.wait()` is not reported where the child is known to have exited: `proc.poll()` or `proc.returncode` was not `None` on every path to the call (`if proc.poll() is not None:`, or after `if proc.returncode is None: return`). It returns the stored exit code at once, with or without a timeout. `proc.communicate()` is reported there too, because it reads the pipes to their end and a process the child started may hold them open. As for futures, an attribute (`self.child`) counts as the same process while the function does not assign it, also when it is a property. Tier: exact, default, for both calls ([`EFF101`](rules/async-blocking-call.md)).

A call through a module object resolves as the same call through an import of the module: `importlib.import_module("time")` and `__import__("time")` with a constant name (a relative one anchored at a constant package or at `__package__`), `sys.modules["time"]` with a constant key, and `getattr(m, "sleep")` on such a module. `__import__("a.b")` gives the package `a`, and the module `a.b` when it takes names: a tuple, or a list nothing changes before the call, fixes that. So `importlib.import_module("time").sleep(1)` in an `async def` is reported as `time.sleep(1)` is. A name, a package, or names to take that heki cannot fix leave the call unresolved, and `sys.modules["m"]` is taken to hold the module `m`. Tier: exact, default ([`EFF101`](rules/async-blocking-call.md) and the other effect rules).

A module variable of the standard library is an instance of the class its stub annotation declares, so a call through it resolves: `sys.stdout.write(...)`, `logging.root.getChild(...)`, `sys.modules[name].__name__`, and the names `from sys import stderr` binds. Passed on as it is, the variable has that class where a catalog row tests an argument's class: `logger.add(sys.stderr)` adds a stream sink, which opens no file. A catalog row for the variable's own member answers first (`os.environ.copy`, `unittest.mock.patch.dict`), a project module that stores the variable's name (`sys.stdout = Tee()`) keeps it unresolved, and the stubs give types only, never an effect: a method of the declared class gets one from a catalog row under its exact name, or from a `[[tool.heki.ecosystem]]` entry for it (`typing.TextIO.write`). An effect boundary with `unresolved = "report"` no longer reports such a call. Tier: exact, default ([`EFF101`](rules/async-blocking-call.md) and the other effect rules).

A function or class that another module binds again holds what that binding may store, and a patch call counts as such a binding: `monkeypatch.setattr(api, "fetch", fake)`, `mock.patch("pkg.api.fetch")` in a `with`, started, or as a decorator, `mocker.patch.object(api, "Fetcher")`, as `api.fetch = fake` does. A store through what a call or a local name gives counts as the store by name does (`get_api().fetch = fake` where `get_api` returns the module `api`). A store of a method's name on an instance (`api.service.fetch = fake`, `setattr(service, "fetch", fake)` after `from pkg.api import service`, `client.fetch = fake` on a local `client = Service()`) counts for every call of the method on that class's instances, as a store on the class does. A store of a method's name through a receiver heki cannot tie to a project class (a parameter without an annotation, `Any`, a protocol, `type(obj)`) may bind its value on an instance or a class of any kind, and one through an instance of a library class (`args.send = hook` with `args: argparse.Namespace`) on an object that may be of that class, so a call of the method there gets a heuristic `EFF101` report, a call of a library class's method too, unless the stored value is certainly no callable: a constant, a display, an instance of a class without `__call__` (and without `__get__` where the receiver may be a class), or a JSON value a loader builds without a hook. What replaces what a library client runs (`session.adapters = {"https://": Offline()}`, `session.request = f`, a change of `session.adapters` in place) is outside the static model ([R1](precision.md#what-a-report-states)), and the client's requests keep their exact report. An adapter mounted through the session's own `mount` counts, also through an object of another module (`shared.session.mount(...)`). What the call returns keeps its class. A special method (`__init__`, `__enter__`) is looked up on the class, so a store of one on an instance keeps the report. Where the binding runs decides who sees it. A test's patch or assignment (in a test file: under `tests/` or `test/`, a `test_*.py` or `*_test.py` file, a `conftest.py`, an app's `tests.py`, or a file the project's pytest settings name) runs only under the test runner. While it lasts, production code a test calls runs the double too, but heki checks production code as it runs in production: the binding counts only for calls in test files, and production code keeps its reports. In test files it also counts where the name is read rather than called: a module or class body alias a test replaces (`api.run = fake` for `run = fetch`), a `Final` constant a test patches (type checkers do not check a test's patch), a table a test changes in place (`api.HANDLERS["run"] = fake`), what a method or a special method (`__iter__`, `__getitem__`) replaced on its class gives, and what a function gives by returning a global a test replaces (`return Client()` while a test patches `api.Client`). A test that changes the object a global holds in place (a method call on it, an item store) adds to what the global holds, as such a change in production code does: after `api.service.fetch()` in a test, test code still reads `api.service` as a `Service`, and after `api.HANDLERS["run"] = fake` a call of `api.HANDLERS["run"]` may run the handler or the fake (heuristic). A test that binds the global again or patches it leaves it unknown for test code. A file decides for its own code, also when a test file and a production file have the same module name. A module's patch of its own name (`mock.patch("tests.test_api.helper")`, `@patch.object(LocalClass, "run")`) counts as its assignment of the name does. In production code, a patch (a pytest plugin the package ships) binds the name again for every caller, as `api.fetch = fake` there does. A call through the name that may run the double has its exact report turned heuristic (with `--heuristic`), with or without the patch's `new`, and a method call on an object a replaced class builds loses its report. A call on what a method returns that may be bound again is heuristic too, as is one on an attribute or item of that result, on what awaiting it gives (an `async def`), on an instance of the class it returns (`-> type[Writer]`, also through a callable it returns or a local that holds it on one path only), on a member of a module it returns, also one read first and called later (`self.paths().Path.cwd()`), on what `getattr(result, name)` or `type(result)` gives, on a local holding it, on an item of a tuple unpacked from it, on what an in-place operator or `object.__new__` makes of it, a call of a method stored from it (`m = result.next; m()`) or handed from it to a function or to `functools.partial` (`invoke(result.touch)`), and a call of a partial object it holds (`result.handlers[0]()`): after `Tools._resolve = other` in production code, `self._resolve(path).write_text(text)` may call `write_text` of another value, so the declared return type is one candidate only. A result passed to a parameter declared with a type is read as that type. A patch of another name, of an attribute of a local object, or of a name outside the project keeps the reports of the other functions.

A class statement or an annotation that reads a class through an import name names one candidate where the module may have bound the name to another object by then: `if FAST: backend = importlib.import_module("pkg.fast")` above `class Client(backend.Backend)`, or a function storing `backend` under `global` that code above the class may have run. So does one that reads the class off a submodule other code replaces on its package (`client: pkg.model.Backend`, `def make() -> pkg.model.Backend`, `list[pkg.model.Backend]` after `pkg.model = remote`); a class imported by name (`from pkg.model import Backend`) is the submodule's own. A call that finds its method past such a base, or on a value so annotated, gets a heuristic `EFF101` report. A method the class binds itself is found before the base and keeps its exact report, and so does a class statement no such binding can precede.

A class call need not give a new instance of the class. A project `__new__` along its MRO may return an object of another class or an instance an earlier call made, and a project function decorating the class or a base may return another object than the class (a subclass overriding a method). A metaclass may change what the call gives too: one whose method stores `__new__` on the class it runs on, or one whose `__call__`, or the next one it may call through `super()`, is bound after the class body. So the `__init__` such a call runs, and a method, a property or `__call__` run on an instance of such a class, however heki typed the instance (a construction, a parameter's annotation, a function's result, `self`), are candidates only: their `EFF101` reports are heuristic. A method read on a class a decorator replaces or on a class deriving from it, also one held in a variable, and `super()` in a class deriving from it are candidates only too. An enumeration's call gives one of its members, a decorator returning its parameter keeps the class, a metaclass that registers its classes or keeps one instance of each in its `__call__` gives an instance of the class, and a `__new__` defined only under `if TYPE_CHECKING:` never runs, so those keep their exact reports.

A class a test file defines is a candidate of a call only for code in test files, as a test's patch is. A call through a project `Protocol` may run any class that implements it structurally: a class with every member the protocol defines, each of whose methods can take every call the protocol's method is declared to take and returns only what it is declared to return. The method takes as many positions, requires no more of them, takes each keyword-only argument under its name, takes any keyword where the protocol's method takes `**kwargs`, and requires no keyword-only argument the protocol's method does not require. Where both annotate a parameter a call binds to the other's, by position or by keyword, it takes every class the protocol's annotation names, so a `dict` parameter takes neither a `Sequence` nor an `object`. Where both annotate the return, each class it returns is one the protocol's method returns or derives from one, so a method returning a `list` implements no protocol method returning a `dict`. A class whose method heki cannot compare stays an implementer: a method a decorator may replace, an overloaded, static or class method, a property, a method defined on two paths, and an annotation naming no class heki knows completely (`Any`, `None`, a class outside the project). A class that names the protocol as a base implements it whatever its methods take. Code outside test files sees the implementers in files that are no test files, since production code runs without the tests, so a fake connection under `tests/` does not make a production `Store.save_all` wait. A call in a test file sees every implementer. A protocol that only test files implement leaves a call in production code unresolved, as it is without the tests. No effect follows from such a call, and a `forbid-calls` entry naming the method the protocol declares still reports it (`EFF201`). A production class whose base a test file defines implements the protocol on its own for production code. A test's call of a production function that itself calls through the protocol follows the production implementers only, as that function is summarized once, for production code. The limit of eight implementers a call follows counts the classes the code sees, so test fakes can take the calls in test files past it while the calls in production code keep following theirs. A call on a union holding a protocol (`v: StatsProvider | Other`, or a value `isinstance(v, (StatsProvider, Other))` narrows) runs what the call runs through each protocol member alone, with the implementers a failed `isinstance` test ruled out left out, and what it runs on each other member. Tier: unchanged. A call through a protocol is never exact, so these reports stay heuristic (with `--heuristic`) and only which of them exist changes. `EFF101` in a test file needs `relax-async-in-tests = false`.

The same holds for the subclasses of a project class. A call through a class may run a method a subclass overrides, and code outside test files sees the subclasses in files that are no test files. So a `SlowConnection(Connection)` under `tests/` does not make a production call through `Connection` wait, also when another test class derives from it, and a property such a class overrides is not read by production code. A call in a test file sees every subclass. The limit of eight overrides a call follows counts the classes the code sees. Tier: an exact report in production code needs every implementation in a production subclass to wait, so a test class that overrides the method without waiting no longer turns the report heuristic, while the call in the test file keeps the heuristic report.

A class the module defines in more than one `class` statement it runs (both branches of an `if`, an `ImportError` fallback, also with the same bases) is the class the statement that ran made, with that statement's body, and heki reads the body of the last statement only. A method call, a property read, a property's value, a call of the class, and what a method returns on an instance of it, or of a class deriving from it, are followed only where every MRO the class may have finds the name in the same class defined once, as for a subclass that defines the method itself. An instance of a base may be the class another statement derives from it. A statement under `if TYPE_CHECKING:` never runs, but heki reads its body as well, so after a statement that runs the class counts as defined twice. Tier: heuristic for the calls and reads that are not followed.

A call through an attribute read on an instance (`self.client.send()`) runs what the project's stores into the instances bind only where nothing else can reach the read. Where a class body of the instance's family binds the name to a call or a function (`client = Quiet()`), or to a display where the stores bind an object of another class or items of one (`client = {}`, `clients = [Quiet()]`), a binding on the class object after its body or `__getattr__` gives a value for it, or a module stores the name through a receiver heki cannot type or through an instance of a library class that an instance of the family may be (one a class of the family derives from; a builtin type, a metaclass, a protocol, an ABC, a class the stubs do not hold, or a standard-library proxy such as `weakref.proxy`; not `threading.local()` or `argparse.Namespace` for a class deriving from neither), or through a receiver read from an attribute without an annotation that more than the constructor of one class stores, or from a global another module stores into, or from either where a store binds it to more than an object made there, an annotated parameter or a literal (`self.target.client = v` where a helper does `h.target = s`, or where `self.target` is `other.target`), an instance holding no value of its own (one whose `__init__` stores it on some paths only, one after a `del`, one `__new__` made alone) reads something else. Such a call, and one through what is read from or returned by the value in turn, is a heuristic report. Where the class body gives an instance without a value of its own an object of another class than the stores bind, so is a call the value reaches through a choice between two values, a loop, a closure, an `await`, a `with` or a `functools.partial`. Where both are containers, that holds of every item unless one class makes them all, the class body's and the stored ones, also the keys of a dictionary and each item of a tuple. A subclass in a test module counts for test code only, and an `__init__` that stores the attribute on each branch of an `if` counts as one that may not. An attribute `__init__` binds to an attribute of a parameter (`self.client = holder.client`) holds what that attribute holds, also where another module defines the class of the parameter, and a call through it is as certain as one through `holder.client`; bound to an attribute of anything else (`self.holder.client`), it is a heuristic report. The value keeps its class for everything else, such as locks, queues and contracts. Tier: heuristic ([`EFF101`](rules/async-blocking-call.md)).

A loop that calls a method on each of its items (the target, or a part of it the target unpacks: `for _, hook in hooks.items()`) runs on each iteration the implementation of that item's class. A heuristic `EFF102` or `EFF103` report through such a call needs the implementation of the class the item is typed with to make the client or send the query, or every override of it in a subclass to. A list of capabilities of which one subclass writes to a database is not reported as writing on every iteration. A call on an object that stays the same across the loop keeps counting one override that leads on. Tier: unchanged, only which heuristic reports exist changes.

An `isinstance` test narrows the value it tests. Where a test of a class the value is not declared with holds, the value is of both classes. A test of a subclass of the declared class narrows it to that subclass. A test of a protocol (`storage: Storage`, `if isinstance(storage, StatsProvider):`) keeps the classes implementing the protocol that the declared class or one of its project subclasses derives from, so a call through it runs no implementation that can never be a `Storage`. A value declared with a union (`Storage | Pool`) keeps, for each member, its class or the implementations below it, and a call runs those. A test of another project class keeps the project subclasses of a declared project class that derive from it, and narrows the value to the tested class when no project class is both, since a class outside the project may be. When no class the value may be implements a tested protocol, the value is of unknown class there, and no report names a method as what a call through it runs. The test narrows the value to the tested class as before when the value is declared with `Any`, `object` or a protocol, when the classes it would keep are more than three and no class it is declared with derives from a tested one, when the tested class is outside the project or has a custom metaclass, and for a test of a project class that is no protocol on a value declared with a class outside the project. Where the classes it would keep are more than a value can have and a class it is declared with is one of the tested ones (`x: Slow | Fast`, `isinstance(x, (Slow, Fast1, Fast2, Fast3))`), or the tested classes are too many as well, the value keeps every class it had before the test. Past a failed test of every class the value is declared with (`if isinstance(service, AssistantService): return`, a tuple of classes, a union with every member tested, a base of the declared class, a class pattern), the value is of unknown class, so no report names a method of those classes as what a call through it runs. Every other call on that branch is reported as before. Past a failed test of a project subclass of the declared class (`service: Base`, `if isinstance(service, CachedService): return`), the value keeps its class, and a call through it runs no override of that subclass or of a class deriving from it, while a sibling's override still counts. Where a path that does not rule the subclass out joins, or after a store, its overrides count again. A value declared with a union keeps its members' overrides, and a failed test of a class outside the project (`isinstance(error, ValueError)` for `error: Exception`) rules out no project subclass of it. A metaclass other than `type` or `abc.ABCMeta` may reject an instance of its class in `__instancecheck__`, so a failed test of such a class rules nothing out. A metaclass that defines `__instancecheck__`, or one heki cannot read, may also pass a value of any class (one that only makes the instances, as a singleton's does, leaves the test to `type`), and `abc.ABCMeta` passes the classes registered with the tested class and those a `__subclasshook__` accepts. Where the project calls `register` on a class (`Svc.register(Quiet)`, `@Svc.register`), gives it a `__subclasshook__`, or gives it a metaclass of the project with an `__instancecheck__` or a `__subclasscheck__` (the class may inherit the hook or the metaclass), a value that passes a test of that class or of a base of it may be of a class heki does not name. A report resting on a call through it is then heuristic, whichever class is registered and whether or not `register` is the one of an ABC, unless every class the value is declared with passes the test. A failed test rules out no registered class. A library or a plugin outside the project may register a class as well, and heki does not look for those registrations. A report is heuristic in the same way past a true test of one member of a union (`x: deque | Slow`, `isinstance(x, Client)` with `class Slow(Client)`) where a project class may derive from the tested class and from a member that does not pass (`class Both(deque, Client)`), by any of its `class` statements or through a base heki does not read, or where an object of any class may be such a member (`object`, `Iterable`, an ABC outside the project). `MUT114` takes a call through a value as running one implementation only where the code at the call establishes the value's class ([`MUT114`](rules/cached-result-mutation.md)), never where it rests on what heki infers has flowed into the value. Where a true test or a class pattern of a class whose metaclass is `abc.ABCMeta` or derives from it holds (an ABC, also through a project base, a base of the `abc`, `collections.abc`, `numbers` or `typing` modules other than `Generic` and `NamedTuple`, or a standard library base the stubs heki bundles derive from one or define with such a metaclass or as a protocol), or may hold (a library base those stubs do not hold), or of a class with a metaclass that may decide the test itself, the class it leaves is one candidate only, and a report resting on a call through the value is heuristic, since a class the test lets through need not define those members as the tested class declares them. A true test of ordinary classes that leaves only instances of those classes decides the class of a value whose class before the test is unknown or established, also on the edge into a join (`if not isinstance(p, Provider): p = Provider()`), and class patterns of several classes (`case Fast() | Live():`, also bound with `as`) decide only that it is one of them. Other rules read the narrowed value as before. A test of an attribute of `self` in a method (`if isinstance(self.svc, Svc): return`) narrows the next read of it in the same way, on both branches, up to anything that may change the attribute: a store of any attribute, a call other than the test, an `await`, or a loop going round again. An attribute that a property, a descriptor, `__getattr__` or `__getattribute__` may supply, on the class or a subclass, is not narrowed, since each read may give a new value.

An identity test with an `object()` sentinel narrows a value that a call given the sentinel returns (`rows.get(key, MISSING)`, `getattr(obj, name, MISSING)`, `next(items, MISSING)`) where the test fails (`if value is MISSING: return`, `if value is not MISSING:`): the value is no longer the sentinel, so of the classes it may be, `object` itself leaves, and what is left is the stored value. A sentinel is a name a module binds once, outside a loop, to a call of the builtin `object()`, which no module binds again, read by its name, imported, or as a member of its module (`marks.MISSING`). Only such a value is narrowed, and only where the call gives no instance of `object` other than the sentinel: a value declared `object`, such as a parameter passed on as the default, a stored value declared `object`, or what a helper declared `-> Row | object` returns, is an instance of `object` too, which the test does not rule out. A test with `==` runs the value's `__eq__` and narrows nothing.

A call of a project function declared `-> TypeIs[C]` (from `typing` or `typing_extensions`) narrows its first positional argument as `isinstance(arg, C)` does: to `C` where the call is true, and away from `C` where it is false. `-> TypeGuard[C]` narrows only where the call is true. `C` may be a class, a union of classes, `None`, or an alias of one. A false `TypeIs` rules nothing out when `C` gives a class type arguments (`Box[int]`, where a `Box[str]` stays) or names a type alias, and a `C` with a member heki cannot resolve (`Literal[False]`) narrows nothing. The function may be named directly, imported from another module, read as a member of a module (`checks.is_svc(v)`), or be a method called on an instance (`self.is_svc(v)`) when every definition the call may run, overrides in project subclasses included, declares the same predicate. heki reads the declaration as it reads a parameter annotation and does not check the body, so a report resting on it has the tier it would have on a value annotated `C`. A function a decorator may replace, an overloaded or `async def` function, a property, a name bound to more than one definition, an argument passed by keyword or after `*` unpacking, and a method named through its class (`f = Checker.is_svc`) narrow nothing.

A call cycle (`EFF114`) that a method has only through a subclass override counts for a caller only when the receiver of the caller can be that subclass. A call through `self` in a base class method reaches the override of a subclass that can be the receiver, and a call through `super()` reaches the base method. An override in a sibling subclass does not count.

`EFF114` reads `except*` clauses as it reads `except` clauses: an `except* Exception:` around a recursion takes the `RecursionError` too. Every `except*` clause whose classes match part of the exception group runs, so what one clause raises goes on past the other clauses of the same `try` to the handlers around it, and so does what no clause takes.

`EFF114` leaves out a clause that binds the exception and hands it on on every path through it: passes it, or text formatted from it, to a call, stores it outside the function's locals, yields it, or returns it. The too-deep input then shows as a failure. A clause that drops it on some path (`continue`, `return None`, a branch without it, a merge such as `error if verbose else None` returned) is still reported.

`EFF114` leaves out a clause that names `RecursionError` (`except (ValueError, RecursionError):`), which handles the error on purpose, and a command line's handler that reports the error and returns an exit status. The status may be a member of an enumeration that mixes `int` in (`Exit.ERROR` of `class Exit(IntEnum)`), and the report and the status may come from a project function the handler calls and runs there (`return fail()`, where `fail` prints the traceback before each of its returns and returns the status), in any module. Tier: heuristic, opt-in, experimental, as before.

The typeshed stubs of `dateutil`, `docutils`, `jsonschema`, `openpyxl`, `pexpect`, `reportlab`, `setuptools`, `six` and `tensorflow` are bundled, so a call on what these libraries return resolves with no stubs installed: `parser.isoparse(text).isoformat()`, `six.ensure_str(value).upper()`, `load_workbook(path).copy_worksheet(sheet).title`, and an attribute of a value annotated with a library class (`ValidationError.message`). The types are those of the release range the stubs describe (assumption R10 in [Rule Precision](precision.md)). They give types and signatures only, never an effect: a catalog row or a `[[tool.heki.ecosystem]]` entry answers first, a project module of the same name is the project's, and a library class with a lowercase name (`pexpect.spawn(...)`) stays untyped. An effect boundary with `unresolved = "report"` no longer reports such a call. Tier: exact, default ([`EFF101`](rules/async-blocking-call.md) and the other effect rules).

A method call on a standard-library value takes the overloads its positional arguments select, so `match.group()` and `match.group(1)` give a `str` and `match.group(1, 2)` a tuple; a call with keyword or unpacked arguments still joins every overload, and so does a module function. A library class written with type arguments keeps them (`re.Match[str]`, `os._Environ[str]`), an operator on two operands of one builtin class, or with a `str` on the right, gives the result the stubs declare (`("A" + s).lower()`, `(n + 1).bit_length()`), and an item of a `TypedDict` at a constant key its class declares has the key's annotated type (`payload["name"].upper()`). Operands of different classes (`s * 2`), an undeclared or computed key and a union of library classes (`str | bytes`) stay unknown. An effect boundary with `unresolved = "report"` no longer reports such a call. Tier: exact, default ([`EFF101`](rules/async-blocking-call.md) and the other effect rules).

`DATA101` (exact, default, [`loop-carried-concat`](rules/loop-carried-concat.md)) also reports an array grown through `numpy.r_[...]` or `numpy.c_[...]` on every iteration (`arr = np.r_[arr, chunk]`), also when a helper returns that concatenation (`arr = grow(arr, chunk)`), as it does for `numpy.hstack`. A loop that first removes items of the array with a call the catalog lists as one (`x = np.delete(x, i)`, then `x = np.append(x, v)`) replaces items rather than accumulating them and is not reported.

`DATA102` (heuristic, opt-in, [`merged-json-kinds`](rules/merged-json-kinds.md)) reports a JSON value hashed or compared where Python merges `true` with `1` and `false` with `0`: a set member, a dict key, a `functools` cache argument without `typed=True`, `==`, `!=`, or `in`. `DATA103` (heuristic, opt-in, [`json-falsy-as-absent`](rules/json-falsy-as-absent.md)) reports a truthiness test of a JSON value that is not declared a container, where a `false`, `0`, or `""` reads as absent. A JSON value is what a call or attribute declared `data-value = "json"` gives (`json.loads`, `tomllib.load`, PyYAML's loaders, and `orjson.loads` are declared in the catalog), and a function declared `data-key = true` keeps the kinds apart ([Configuration](configuration.md)), as does a tuple holding the value beside its type (`(type(v), v)`); `DATA102` also takes a value of a declared union of `bool` and a number. A value whose type at the site holds only one of the kinds, as declared or narrowed by `isinstance` or a `match` pattern, is no site, and `DATA102` does not follow such a value past a return or a project call, nor a value a function annotated `-> str | None` returns. A tuple keeps the position of the value apart from its other items: the index `enumerate()` pairs with an item and the key `.items()` pairs with a value are no JSON values. Both follow the value through the calls of the project and report each site where the value meets it, or the call handing it to a function that does. The value is followed into a comprehension or generator expression iterating it, on every Python version, and the site there is reported in the function it is written in; a generator gives back what it yields, and `next()` an item of what it is handed. An attribute declared `data-value` holds on instances of the class's subclasses too, up to one that declares or stores the attribute itself, and pydantic's `model_validate_json`, `model_validate_strings`, `parse_obj`, `parse_raw` and `parse_file` give an instance of the class they are called on.

`DATA105` (opt-in, [`quoted-git-pathnames`](rules/quoted-git-pathnames.md)) reports a line of git's output listing pathnames without `-z` (`git diff --name-only`, `git ls-files`, `git status --porcelain`) used as a file's name: a path made of it, `open`, an `os.path` function, and, for a listing of whole names, a set member, a dict key, `in`, `startswith`, or `fnmatch`. git writes a name holding a byte above 0x7f, a `"`, a `\`, or a control character in quotes, with its bytes as octal escapes, so such a line names no file. heki reads the command line where `subprocess.run(...).stdout` or `subprocess.check_output(...)` runs it, also through the project's wrappers (`_git(root, "diff", "--name-only", base)` with `def _git(root, *args)`), and follows the output through `split`, `splitlines`, `strip`, items, comprehensions, and the calls of the project. A command with `-z` or run with `-c core.quotepath=off` is no report. Its reports are warnings.

A function handed to a thread or process pool runs once per item for these rules:
`executor.submit(f, ...)` in a loop counts as a call of `f` on every iteration, and
`executor.map(f, items)` as one call of `f` per item, for the `concurrent.futures` executors;
`loop.run_in_executor(executor, f, ...)` in a loop is the same. `EFF102` then reports a client `f`
makes per item, and `EFF103` a query `f` sends per item. Through a pool both reports are heuristic
(with `--heuristic`), since the pool runs `f` after `submit` returns. A worker in another process
(`ProcessPoolExecutor`, `anyio.to_process.run_sync`) runs on copies of its arguments, so what it
changes in them does not reach the caller, and rules that follow changes to the caller's objects
do not follow it there.

When a worker runs `itemgetter("id")` on each row, a catalogued query in
`__getitem__` counts once per row. The worker does the waiting. In
`await anyio.to_thread.run_sync(itemgetter("id"), row, limiter=None)`, the worker API
uses the limiter and passes just `row` to the getter.

A function handed to a project helper runs where the helper calls it. heki follows a helper that
calls its parameter (`each(items, visit)` calling `visit(item)`), directly, in a nested function,
or by handing the parameter on to another project function: by name, as an attribute of an import
(`helpers.each(items, visit)`), or as a method of its own receiver (`self.each(items, visit)`,
where every project implementation of the method may run). A module handed as an argument is
followed too: a helper that calls a member of a parameter with no annotation or one annotated
`types.ModuleType` (`c.save(item)`) runs the module's function of that name when the caller
passes a project module, also one that a function returns on every path. A tuple display handed
to a helper that calls an item of its parameter at a constant position (`checks[0](node)`, or
`first(node)` after `first, second = checks`), or hands it on as itself to a function that does,
runs the element at that position, when no `*` element comes before it. Where the helper hands
the module or the tuple on to a function heki does not follow it into (a method of another
object), an effect boundary with `unresolved = "report"` reports a call of a member or an item
there that the helper itself does not call. Where the helper calls
its parameter itself, or hands it on as itself to project functions, the function runs on the helper's paths of that call, and through a hand-on on
the second helper's paths, mapped across the call handing it on: a call whose arguments fail the
helper's test around it (`maybe(fetch, False)` with `if enabled: return fn()`, or
`maybe_on(fetch, False)` with `def maybe_on(fn, enabled): return maybe(fn, enabled)`) runs nothing
there, and a helper that calls it on every normal return (`def call(fn): return fn()`, or
`def hand_on(fn): return call(fn)`) gives the exact `EFF101` report the direct call gives, when
that call can be no other value (a helper that may replace it first, `if not enabled: fn = noop`,
keeps the heuristic report, and so does a hand-on within a recursion or into a nested function).
Otherwise
`EFF101` reports a blocking call reached this way as heuristic (with `--heuristic`). Nothing runs on the caller's thread through
a generator function, an `async def` the call does not await, or a function an offloading
decorator runs on a worker (`@sync_to_async`, `@database_sync_to_async`), whether it is the
helper, a function the helper hands the value on to, or the function handed over. Below a
decorator that heki does not know to leave an `async def` on the event loop, the reports of its body
are heuristic: it may run the coroutine on a worker (`asyncio.to_thread(asyncio.run, fn())`).

A `contextmanager` generator's body runs where the caller enters the manager its call makes (`with transaction(db):`,
a `with` over a name bound to it, `ExitStack.enter_context`, or `__enter__()` called by hand), and the report is at the
call. A manager the caller only returns, stores, or hands to another call may be entered by the code that gets it.
heki does not follow it there and reports nothing for its body.

A `with` statement in an `async def` runs the `__enter__` and `__exit__` of the project class it opens,
so a blocking call in one of them is reported at the `with` statement, as a heuristic report. A default
`heki check` withholds it (on a project with no heki configuration, it says how many heuristic reports it did not show). `--heuristic`, `lint.heuristic = true`,
or selecting `EFF101` (`--select EFF101`) shows it. The same call written out as `scope.__enter__()` can be exact, when
`__enter__` makes the waiting call on every path (a wait under a flag stays heuristic) and the other premises of an exact report (listed on the rule page) hold.
The rule that fits the call reports it: `EFF101` for a wait, `EFF105`
for the file system. Every rule sees these calls, so a report does not depend on which other rules are
selected. `async with` is not followed: its `__aenter__` and `__aexit__` run on the loop.
Iterating an instance of a project class that takes `__iter__` from `Sequence` (a `for` loop, a
comprehension, an unpacking such as `first, *rest = pages`, a sequence pattern) runs its
`__getitem__` for each item, reported at the target in the same way. A class with its own
`__iter__` and a subclass of `list` run no `__getitem__` there.

In an [effect boundary](#contracts-for-execution-effects) (`EFF201`, heuristic, contract), a
call of such a parameter is judged by what every followed call binds it to: the functions, or
the modules' functions of the member's name, and their effects. With `unresolved = "report"`,
the call stays a call heki cannot resolve when the parameter is the scope function's own, an
argument is unpacked with `*`, the parameter is rebound before the call, a nested function runs
away from the function that defines it, or the member is a class (constructing it is not
followed). Only modules are followed for members: an instance passed in place of the module, a
method's receiver (`self`), and a parameter annotated with a class are not.

The first page of the docs shows [`EFF101` two helpers below an `async def` and `EFF103` one helper below a loop](index.md), with their output.

The chain a blocking-call report shows (`EFF101`, both tiers, and `EFF105`) is one real path to the call, chosen in this order: a path the call's arguments allow (a helper that dispatches on `isinstance(item, Response)` shows the branch an argument of known class takes), then a path on the normal flow before one through cleanup code (an `except` handler or a `finally` body), then the shortest. Which path is shown never decides whether the report exists or its tier. Output folds many reports into one (`(+N more)`) only when they reach the same blocking call through the same helper: sites that call one API directly still fold together, and sites that reach different blocking calls through different helpers stay separate groups.

`EFF102` and `EFF103` reports fold the same way, per rule, certainty and severity: when more than ten loops reach one API in the same helper, output shows the first with `(+N more)`. Loops that each contain a call of their own do not fold together. Suppression comments, baselines, `--since` and `--touched` read the reports before they are folded.

A test in a helper that an argument decides (`isinstance`, `hasattr`, a `None` test) follows the argument when the caller knows its exact class: a constant, a literal default of an omitted argument, a display or comprehension, an `io.StringIO` or `io.BytesIO` it constructs, or the result of a call of plain project functions whose every return is a constant or display of one class (`snapshot = permission_snapshot()`, where every return is a dict). An `async def` returns a coroutine, so its returns decide nothing, unless an override in a subclass may run instead. An instance of a subclass does not count. Such an argument fails an `isinstance` test of project classes whose bases are project classes without a metaclass or builtin classes (`wait(3)` against `class Job`, `None` against `class Failed(Exception)`). A test of an ABC, a protocol, or a class with a metaclass stays open, since its metaclass may answer otherwise. An `isinstance` test also follows the caller's own parameter passed on as itself. `self` is an instance of its method's class or of a subclass, and so is a parameter annotated with one class, without `Optional` or a `None` default, of the class it names (R2). A test of that class or of a base of it holds (`infer_model(model)` in `def wrap(model: Model)` takes the branch of `isinstance(model, Model)`), and a test of another class stays open, since a subclass may derive from both. A call's result or a loop's item decides no such test, since one typed `Model` may be `None`. A comparison of the parameter with literals (`selection == "python"`, `!=`, `in` or `not in` a tuple, list or set display of literals, a `match` case) follows a string, number or `None` argument: strings equal by their text, and numbers by their value (`True == 1`, `2.0 == 2`). A float with a fraction decides no comparison. A branch the argument rules out reaches nothing, so the effects behind it are not reported for that call. A helper that reaches one effect in several branches under different tests (`if delay is not None: time.sleep(delay)`, then the same for `backoff`) reaches it at a call unless the arguments rule out every branch, so `pause()` does not wait. With more than four such branches, or more than four tests in one, only the tests every branch needs count.

The async rules `EFF101`, `EFF105`, and `EFF106` skip test code as pytest finds it (`relax-async-in-tests`, on by default): the functions of `test_*.py` and `*_test.py` files, `conftest.py`, files under `test/` or `tests/`, an app's `tests.py` (Django's test runner), and the files the `python_files` setting of the pytest settings file in use names (`pytest.toml`, `.pytest.toml`, `pytest.ini`, `.pytest.ini`, `pyproject.toml`, `tox.ini`, `setup.cfg`, the first one pytest takes). When `testpaths` is set, a configured name counts only below those directories, so `python_files = *.py` with `testpaths = tests` leaves `app/models.py` production code. When none of its entries finds a file or a directory, pytest searches the whole project instead, and a configured name counts everywhere. Tier: unchanged; only which files are skipped changes. The rules that report slower code (`EFF102`, `EFF103`, `EFF105`, `DATA101`, and the `OPT` rules) skip the same test code under `relax-slowdown-in-tests`, on by default; a report of `EFF105` in test code needs both settings set to `false`. Test code is decided by the file: a `test_*` function in any other file (a statistical `test_causality`, an endpoint `test_connection`, a benchmark in `examples/`) is production code, as pytest collects tests only from the files its `python_files` names.

## 🔧 Rules to switch on

These rules are off by default. Name one in `extend-select` or with `--extend-select EFF105`, which shows every report of it. A prefix such as `EFF`, or `ALL`, runs those that are not experimental and shows their exact reports.

```toml
# heki.toml
[lint]
extend-select = ["EFF105", "EFF107"]
```

| Rule | Reports | Tier |
| --- | --- | --- |
| [`EFF105`](rules/async-blocking-fs.md) | a call in an `async def` that always runs blocking local file I/O on the event loop | exact, opt-in |
| [`EFF107`](rules/unretained-async-task.md) | an `asyncio.create_task` result bound to a local variable that is never awaited, returned, or stored; a call whose result is discarded is not reported | heuristic, opt-in |
| [`EFF112`](rules/set-order-output.md) | the iteration order of a set of strings, which changes between runs, or of a directory listing, which differs between file systems, reaching a file, a stream, or a serializer, in the function taking it or across calls and attributes | heuristic, experimental, opt-in |
| [`EFF114`](rules/recursion-error-as-value.md) | an `except` around a recursion that takes the `RecursionError` and goes on, so the result depends on the stack depth | heuristic, experimental, opt-in |
| [`EFF115`](rules/async-def-as-sync-callback.md) | an `async def` handed to a library call that does not await it (a thread target, an executor function, a signal handler), so the body never runs | heuristic, experimental, opt-in |
| [`EFF124`](rules/retry-repeats-effects.md) | a second attempt of a call over the same input that repeats what the first attempt did to the output, module globals, or an object both attempts share: a retry in an `except` clause, in a retry loop, or after a raise into an enclosing `try` whose handler retries, for the classes the clause's `isinstance` and type-guard checks let on, also through the project functions it passes the exception to | heuristic, opt-in |
| [`EFF125`](rules/path-changed-while-open.md) | a path renamed, replaced or deleted (`os.replace`, `Path.unlink`, `shutil.rmtree`), directly or through calls that make the change whenever they return, while a `with` of the same function holds a handle on it or on a path below it open (`open`, `os.scandir`, `zipfile.ZipFile`, a `NamedTemporaryFile` kept on disk): Windows refuses the change with `PermissionError`. A change gated off Windows (a test of `sys.platform` or `os.name`, also with `in` a tuple of names, joined to other conditions by `and`, or returned by a project function), made after the holder changes the working directory, made after a loop over a listing that can run out of items (it closes itself there), or retried on `PermissionError` is no report | heuristic, opt-in |
| [`EFF126`](rules/relation-query-per-row.md) | a loop over the rows of a SQLAlchemy, SQLModel or Django query that reads a collection of each row (`order.items`), or two or more relations of it, which the query did not load (`selectinload`, `prefetch_related`), directly or through calls: each read runs a query of its own | heuristic, opt-in |
| [`DATA104`](rules/invalid-regex-pattern.md) | the `pattern` of a pydantic model's field that the Rust `regex` engine the model's configuration chooses refuses (look-around, backreferences), so building the model raises `SchemaError` | heuristic, opt-in |

`EFF112` follows the order through formatting, string concatenation, the iteration of an ordered value, the calls of the project, the places of a tuple (`text, count = parse(source)` takes the order only in the item holding it), and attributes of objects: an attribute keeps the order stored in it for every function reading it on an instance of the class, of a class derived from it, or of a class it derives from, in any module. It also follows template strings: a template holds the values of its replacement fields in order, and `string.templatelib.convert` formats one as `repr()` does.

Sorting breaks the dependence on input order when there is no key or when the key distinguishes every pair of elements. A lambda can return the element itself or a tuple containing it in any position (`key=lambda n: (n.lower(), n)`, `key=lambda n: (n, len(n))`). Every branch must do so, as in `key=lambda n: (alias[n], n) if n in alias else (n, "")`. The key of a mapping's items and the name of an entry listed from one directory also distinguish the inputs.

For `key=rank`, every definition of `rank` in the same module must distinguish the inputs. A decorator can replace a local key, so heki checks the function's local imports and parameters to identify the decorator. With other keys such as `key=str.lower`, `key=len`, or a function from another module, heki assumes that ties can preserve the set's or listing's order. The report names the key. `EFF112` is heuristic, experimental, and opt-in.

`DATA104` reads the model's configuration along its bases, in other modules too: the class keywords and the `model_config` of each project class, merged as pydantic merges them: the class's own setting, else its direct bases in the order the class statement names them, a later base winning. A base that is no pydantic model gives the `model_config` of the first class along its own MRO that binds one. A model choosing `"python-re"` is not checked yet. Tier: heuristic, opt-in.

Experimental rules can change or go away between releases. [Experimental Features](experimental.md) says why each one is marked.

## 🔒 Exclusive use and lock safety

Some objects allow one user at a time: a lock, a stream reader, a database connection. These rules report code that breaks that. The opt-in ones (`EFF106` and `EFF110`) are off until you name them in `extend-select`, for example `--extend-select EFF106`: both are heuristic, so a prefix or `ALL` shows no report of them without `--heuristic`.

```toml
# heki.toml
[lint]
extend-select = ["EFF106", "EFF110"]
```

### An exclusive object used by tasks started together

A stream reader, an asyncpg connection, or a WebSocket runs one operation at a time. `EFF110` reports tasks started together (`asyncio.gather`, a task group) that all use the same one, so the second call raises. Tier: heuristic, experimental, opt-in ([`EFF110`](rules/exclusive-object-fanout.md)).

```python
import asyncio


class FrameClient:
    def __init__(self, reader: asyncio.StreamReader) -> None:
        self._reader = reader

    async def read_frame(self) -> bytes:
        return await self._reader.readexactly(4)

    async def read_frames(self, count: int) -> list[bytes]:
        return await asyncio.gather(*(self.read_frame() for _ in range(count)))  # EFF110
```

heki reports: `FrameClient.read_frames` starts a task for every item, each using `self._reader` (`asyncio.gather`); `asyncio.StreamReader` allows one operation at a time, so the second task's call raises. Read the frames one after another instead.

### A lock taken again while it is held

`threading.Lock` and `asyncio.Lock` are not reentrant. A method that holds the lock and calls another method that takes it waits for itself. `EFF109` reports the second take, directly or through a call. A sync `acquire()` counts when it waits without limit (`acquire()`, `acquire(True)`, `acquire(timeout=-1)`, `acquire(True, -1)`); `blocking=False`, a timeout of 0 or more, and non-literal, starred or unknown arguments are not judged. A module gets no report when it starts a task, or a thread running one of its own functions, that releases a lock it is handed: any lock of the module may be given back that way. A lock of a class the project derives from gets a heuristic report when a subclass binds how the lock is taken or given back, or derives from a library's class that may. Tier: exact, default; its heuristic reports, where a helper takes the lock on some paths only, appear with `--heuristic` ([`EFF109`](rules/lock-reacquired-while-held.md)).

```python
# app/m.py
import threading


class Registry:
    def __init__(self) -> None:
        self._lock = threading.Lock()
        self._items: dict[str, int] = {}

    def size(self) -> int:
        with self._lock:
            return len(self._items)

    def add(self, key: str) -> int:
        with self._lock:
            self._items[key] = 1
            return self.size()  # EFF109
```

heki reports: `Registry.add` calls `app.m.Registry.size`, which takes `self._lock` while `Registry.add` holds it (taken at line 14); `threading.Lock` is not reentrant, so this waits forever. Move the body of `size` into a helper that does not take the lock, and call that one.

### A write without the lock its other writes hold

When one method changes a field holding a lock, every method that changes it needs the same lock. `EFF117` reports a write that holds none while another write of the same state holds a thread lock, and a thread heki resolves can run one of them while the other runs. A `threading.Thread` starts at its `start()`, not where it is made, so a constructor that only makes one shares nothing with it. One handed to a project function that the maker never starts itself starts at that call (`self._begin(t)`). Two writes that only the one thread of a start can run are not reported: a thread started once in a module body or a constructor, or one started after a test that the thread kept in an attribute is not alive (`if self._t is not None and self._t.is_alive(): return`). A container a class body binds is shared by every instance, and so is one handed to several `threading.Thread` objects: changes of those stay reported, also between two subclasses whose instances each run only one of the two methods. Writes that cannot lose each other's update are not reported either: items of a dict under different constant keys (`self.stats["expired"] += 1` and `self.stats["leases"] += 1`), and two stores of one constant in one place (`self._stopped = True` on both sides). A lazy initialization (`if getattr(self, "_pending", None) is None: self._pending = {}`) of an attribute the constructor binds on every path to an object the class makes or to a value that cannot be `None` (a parameter annotated without `None`, `pending or {}`), and that nothing sets to `None` or deletes, never runs on a built instance, and its write is not reported. One in code that runs while the instance is built, or in a class whose instances pickle may rebuild without the attribute, stays reported. A lock read with `getattr`, a constant name, and no default or a `None` default (`lock = getattr(self, "_lock", None)`, then `with lock:`) is the lock the attribute holds, and a condition made on a lock (`self._cond = threading.Condition(self._lock)`) is that lock: the report names the lock. State of the process counts as shared state, each piece on its own: the environment variables (`os.environ`, `os.putenv`), a file descriptor `os.dup2` replaces (`fd 2`), the standard streams, the working directory, `sys.path`, `sys.modules`, the warning filters, the umask, and the locale. An update can be lost. Tier: heuristic, runs with `--heuristic` ([`EFF117`](rules/unlocked-write-of-guarded-state.md)).

```python
import threading


class Stats:
    def __init__(self) -> None:
        self._lock = threading.Lock()
        self.received = 0

    def start(self) -> None:
        threading.Thread(target=self._read).start()

    def _read(self) -> None:
        with self._lock:
            self.received += 1

    def reset(self) -> None:
        self.received = 0  # EFF117
```

heki reports: `Stats.reset` assigns `self.received` where heki finds no lock held, while `Stats._read` assigns it holding `self._lock`; `Stats._read` can run on another thread, so the two writes can interleave and one can lose the other's update. Take the lock in `reset` too.

### I/O while holding a lock

A lock held across a network call or an `await` makes every other user of the lock wait for the slow call. `EFF106` reports an `await` or blocking network I/O while a `threading` lock or a database transaction is held. Tier: heuristic, opt-in ([`EFF106`](rules/lock-or-tx-held-across-io.md)).

```python
# app/sync.py
import threading

import requests

_lock = threading.Lock()


def refresh(url: str) -> str:
    with _lock:
        return requests.get(url, timeout=5).text
```

```console
$ heki check
app/sync.py:10:16: EFF106 (lock-or-tx-held-across-io) [warning, heuristic] `refresh` calls `requests.get` (blocking network I/O) while holding the synchronous `threading.Lock` taken at line 9
   |
10 |         return requests.get(url, timeout=5).text
   |                ^
  = related: app/sync.py:10:16: `refresh` calls `requests.get`
  = help: make the request before taking the lock and hold it only for the update

Checked 2 file(s) (3 function(s)) with 13 rule(s) for changes to objects other code holds, blocking calls and other side effects, slow pandas and NumPy building, slow code in loops, and imports: no errors, 1 warning(s) (1 heuristic).
...
```

Make the request before taking the lock and hold it only for the update.

## ⏳ Resource and cancellation lifetimes

Work around a resource can end early. A cancelled task stops at its next checkpoint, and cleanup that runs after the cancellation can be stopped the same way, so the resource is never released. Each rule in this part reports one way the end of a scope leaves a resource in the wrong state. The rules are listed as entries of their own, so a new one is one more entry.

### Cleanup that stops at a cancellation checkpoint

A `finally` body, an `except` that takes the cancellation, or an `__aexit__` that awaits a call reaching an AnyIO or Trio cancellation checkpoint is cut short in a cancelled scope: the await raises the cancellation again and the rest of the cleanup does not run. `EFF118` reports it when no shield is on the way. A shield is a `CancelScope` with `shield=True` by the public name (`anyio.CancelScope`) or by the path that defines it (`anyio._core._tasks.CancelScope`). Tier: heuristic, runs with `--heuristic` ([`EFF118`](rules/unshielded-cleanup-checkpoint.md)).

An `except*` clause that takes the cancellation is a cleanup as an `except` clause is. Only the first clause of a `try` that takes it counts: a later clause does not run for it, also when the first raises it again (`except* anyio.get_cancelled_exc_class(): raise`), since what a clause raises is taken by no clause of the same `try`.

```python
# app/m.py
import anyio


async def delete_group(name: str) -> None:
    await anyio.to_thread.run_sync(delete_container_group, name)


async def run(name: str) -> None:
    try:
        await watch(name)
    finally:
        await delete_group(name)  # EFF118
        log_deleted(name)
```

heki reports: `run` awaits `app.m.delete_group` in a `finally` body, which reaches the cancellation checkpoint `anyio.to_thread.run_sync` 2 calls down with no shield on the way: in a cancelled scope the await raises the cancellation and the rest of the cleanup does not run. Shield the cleanup:

```python
    finally:
        with anyio.CancelScope(shield=True):
            await delete_group(name)
        log_deleted(name)
```

A generator that yields inside a cancel scope of the running task (a task group, a nursery, `asyncio.timeout`, a cancel scope) leaves the scope open in the consumer's task while it is suspended: a timeout firing or a child task failing cancels the code iterating the generator, and a consumer that stops iterating leaves the scope to be exited from the finalizer, in another task. `EFF119` reports such a `yield`, also through project context managers that hold a scope across their own `yield`, across modules, and through the library context managers the catalog lists as holding one across their `yield` (pydantic-ai's `Agent.iter` and `Agent.run_stream`, the MCP clients, `trio_websocket.open_websocket`); another library's context manager can be declared with `task-scope = true` in `[[ecosystem]]`. A `contextmanager`, `asynccontextmanager`, fixture, or `trio.as_safe_channel` generator is no report, nor is a generator the project only hands to `fastapi.Depends` or another call the catalog says makes a context manager of it (`wraps-generator`). Tier: heuristic, opt-in (`extend-select = ["EFF119"]`) ([`EFF119`](rules/yield-in-cancel-scope.md)).

```python
async def watch(stream):
    async with asyncio.timeout(30):
        async for event in stream:
            yield event  # EFF119
```

heki reports: `watch` yields while the `asyncio.timeout` scope, entered at line 2, is open: a cancellation of the scope while the generator is suspended lands in the code iterating it. Bound only the wait for the next item, and yield outside the scope.

## 📜 Contracts for execution effects

`effect-boundaries` marks code that must stay free of an effect: a render function that makes no blocking call, a decision pass that writes no model state, a generator that does not read the environment. Any function in scope that reaches the effect, directly or through calls, is reported as [`EFF201`](rules/effect-boundary-violation.md) (heuristic, contract). Its reports fail the run unless the table sets `fail = false`.

```toml
# heki.toml
[[effect-boundaries]]
name = "pure-render"
scopes = ["app.render.*"]
forbid = ["blocking"]
message = "render from data the caller already loaded"
```

`exclude` beside `scopes` leaves part of a package out, the functions added to it later included: `scopes = ["app.*"]` with `exclude = ["app.settings"]` keeps the code of `app.settings` out of the boundary, and a call of it from the scope is still reported. A function table in `scopes` has an `exclude` that takes code out of that table only (`{ modules = ["app.*"], exclude = ["app.settings"] }`, [Leaving part of a scope out](contracts/effects.md#leaving-part-of-a-scope-out)).

With `fresh-objects = "allow"`, a call can finish building a new object through a parameter. If `node.publish(node)` stores its argument before writing `self.flag`, the boundary counts the write. If it stores the argument only after the write, the write still constructs the object. A store under a test of the helper's flag (`if register: KEPT.append(child)`) counts only at a call that may pass the test: `add_child(parent, child, register=False)` hands over a `child` nothing kept.

The same distinction applies to a copy. For a plain class, setting `copy.copy(node).flag` can be part of constructing the copy. Restoring state can read the copy's `__dict__`. If a descriptor for `__dict__` can save the copy in a shared list, `EFF201` counts the later write to `flag` even with `fresh-objects = "allow"`. This can happen with either `copy.copy` or `copy.deepcopy`.

When `row.__getitem__` is asynchronous, `await itemgetter(key)(row)` runs its body even if the key is known only at runtime. The boundary checks effects in that body. A getter with several keys returns a tuple. Creating the tuple leaves the individual coroutines unawaited.

A class in `scopes` covers its class body: the code of a `class` statement the module body runs (its bases, keywords, and body) is the class's, checked and reported under the class's name, also when the body is too large for heki to model, and the module body is checked without it. `exclude` naming the class takes its body out with its methods, and a class and a function of one name (one in each branch of an `if`) are both checked ([Configuration: effect-boundaries](contracts/effects.md#effect-boundaries)).

A scope can name the functions and lambdas passed to one parameter of a callable, `scopes = [{ passed-to = "app.passes.PassSpec", parameter = "run" }]`: the functions, methods, bound methods, `functools.partial` objects, and lambdas the calls of `PassSpec` pass as `run`, in any module and wherever they are defined, so the `run` steps are judged and the `when` gates beside them are not (heuristic, contract). `passed-to` names the callable where it is defined: a class, a module-level function, or a method through its class (`app.events.Registry.register`), which selects the calls of the method on the class, a project subclass, or an instance of one, as heki types the receiver (`registry.register("done", on=save)`), and a call heki does not resolve (more overrides of the method than it follows) selects nothing. Every parameter of such a lambda passed to a class or function takes its class from the `Callable[[A, B], R]` annotation of the parameter it is passed to, in any module. Each parameter keeps its class only where every use of the lambda gives it the same one, so a use that gives a position another class, or a use with no annotation (the lambda also called or returned), leaves that position without one. Where the annotation gives a position no class (the type variables of a generic class, `Callable[[P, S], bool]`), or the lambda is passed to a method, a `[[tool.heki.lambda-parameters]]` table with the same `passed-to` and `parameter` gives the classes by position, `classes = ["app.host.Parser", "app.state.*"]` (a class, a protocol, or the classes of a module by a pattern), and the read, call, and write rules see through them as through an annotation. The types belong to the lambdas, so every contract kind reads them ([Types of the lambdas' parameters](contracts/effects.md#types-of-the-lambdas-parameters)). A read through a parameter of several classes is a read of those that may have the name: one of them, a base, or a subclass declares it or the code stores it, or a class gets names heki cannot list (`__getattr__`, a store under a computed name; a `__setstate__` restoring the namespace from its state is none). A name none of them can have is read as on an object of unknown class. A call through a subscripted class, `PassSpec[Parser, State](...)`, is selected like `PassSpec(...)`, unless the project defines the subscript (a `__class_getitem__` of the class, or a metaclass). See [Configuration: effect-boundaries](contracts/effects.md#effect-boundaries).

A `effect-boundaries` contract that lists every allowed site itself can keep its reports out of a Ratchet baseline with [`baseline = "never"`](contracts/governance.md#keeping-a-contract-out-of-the-baseline).

`render_page` in `app/render.py` calls `load_title`, which calls `requests.get`:

```console
$ heki check
app/render.py:5:19: EFF201 (effect-boundary-violation) [error, heuristic] `render_page` reaches blocking-net (`requests.get` via `app.loader.load_title`), which effect boundary `pure-render` forbids
  |
5 |     return f"<h1>{load_title(page_id)}</h1>"
  |                   ^
  = related: app/render.py:5:19: `render_page` calls `app.loader.load_title`
  = related: app/loader.py:5:12: `load_title` calls `requests.get`
  = help: render from data the caller already loaded

Found 1 error(s) in 3 file(s) (1 heuristic).
```

The run exits with code 1. `forbid` takes tokens such as `pure`, `io`, `net`, `spawns`, `global-state`, `unknown`, `blocking`, `blocking-net`, `blocking-db`, `sleep`, `mutates-params`, `reads-environment`, `reads-environment-variables` (its part reading the environment variables), `import-probes`, `writes-environment-variables` (calling `os.putenv`, or changing an entry of `os.environ`, directly, through a callee, or with `monkeypatch.setenv`), and `nondeterminism` (calling what reads the clock or draws a random value, such as `datetime.datetime.now` or `uuid.uuid4`). An `importlib.import_module` call reads no environment when every name it may take is one of the project's modules: a string constant, a value of a module's table of strings (`_LOADERS[kind]`), or a string the parameter's `Literal` annotation allows. [`effect-boundaries`](contracts/effects.md#effect-boundaries) lists them all with their extra keys.

A blocking call in an `async def` that the boundary forbids and that `EFF101` or `EFF105` reports too has a report of each rule, each with its own tier, suppression comment and baseline entry. The `full` output shows the two as one entry where they go through the same calls ([Output Formats](output-formats.md#reports-at-one-place)). Tier: heuristic, contract ([`EFF201`](rules/effect-boundary-violation.md)).

`forbid-writes` and `allow-writes` take the targets `write-owners` takes, [attribute tables](contracts/advanced.md#attribute-tables) included, also the items of a project class that derives from a builtin `dict`, `list`, or `set` (`Imports[*]`, `Imports["typing"]`). An entry naming a name of a project module (`pkg.api.HANDLERS`) judges its stores and its changes in place (`api.HANDLERS.append(f)`, `HANDLERS[k] = v` through an import) as `MUT201` does. An attribute pattern such as `Model.*` never names the items, so a boundary that guards them lists them on their own.

`forbid-calls` entries name callees, also functions outside the project (`os.getenv`), and `allow-calls` lists the callees the boundary allows. An entry with an argument list (`'os.getenv("HOME")'`) is a configuration error: an entry names a callee, and heki matches no argument values. A [project test](contracts/project-checks.md) that reads the calls with Python's `ast` checks the values instead, and [`heki inspect`](coding-agents.md#what-a-function-does-heki-inspect-experimental) tells which project function a call runs (`EFF201`, heuristic, contract).

A value that an annotation declares as a union of up to eight classes is each of them, so a call on it reaches the method of each class; a union that different assignments join keeps three. On a parameter, the method of one class runs only where the caller may pass an instance of that class: a caller passing an instance it constructs of another class, or its own `self`, a parameter it annotates or another value it types with a class neither deriving from that class nor derived from it, runs none of it (`_Stream(self)` in the async class of a library whose shared helper takes the sync class or the async one). A parameter an `isinstance` test or a class pattern on the path to the call narrows to a class outside the annotated class's family (`cache: Store`, `if isinstance(cache, Disk):`) may be that class, one registered with an ABC or deriving from both, so the method of any class of the union related to it may run, and the caller's callers decide, as for an unannotated parameter. A member of a union that assignments join keeps the class its construction gives exactly (`stream = io.StringIO()` on one path, `stream = Truncating()` on the other), so a method it runs calls no subclass's override. A loop over a `TypedDict`'s keys or items that calls `setattr(obj, name, value)` writes the keys the class declares only for a closed `TypedDict` (`closed=True` or `extra_items=Never`, or a base that is closed). For an open one the write stays an attribute named at run time (`unresolved-writes`), because a subclass value may carry more keys.

A `forbid-calls` entry may name a class outside the project. With `references = "calls-and-bases"` or `"all"` in the boundary, a class statement in scope naming it among its bases (`class T(unittest.TestCase)`) reaches it, and so does one naming a project class deriving from it in any module, as for `call-owners` (`EFF201`, heuristic, contract, opt-in through `references`).

A `scopes`, `exclude`, or `allow-calls` entry naming a method (`Class.method`) names that method only. A [function table](contracts/advanced.md#function-tables) names a method and its overrides in the project subclasses of a class (`{ subclasses-of = ["pkg.Base"], methods = "run" }`), so a subclass written later is in scope, left out, or allowed with no change of the configuration.

`forbid-reads` and `allow-reads` keep a scope's reads to a list, the way `forbid-writes` and `allow-writes` do for writes (opt-in, contract). A reached read of a `Class.attr` entry or an [attribute table](contracts/advanced.md#attribute-tables) of `forbid-reads` that no `allow-reads` entry names is reported under `EFF201`, in every form a read takes, also a call of an `operator.attrgetter` object made with constant names, wherever it is made and held (`KEY = attrgetter("size")` in a module, then `KEY(node)` or `sorted(nodes, key=KEY)`): a dotted name reads each attribute on the way, and a call of an `operator.itemgetter` object runs the same subscript as `obj[key]`. Each constant key in `itemgetter("a", "b")(obj)` is supplied to a separate call of `__getitem__`, even when the method has a default for the key. heki keeps up to 256 arguments per getter, provided the argument count plus the number of bytes in the text is at most 4,096. Expanding the names and keys shares a limit across the calls in a function. Beyond either limit heki treats the name or key as unknown. With `sorted(rows, key=itemgetter(key))` the lookup runs on the calling thread. A key that opens a client or sends a query in a property getter or subscript method does so for each row. The number of rows determines whether `EFF102` or `EFF103` reports it. With `pool.map(itemgetter(key), rows)` a worker runs the lookup, so its blocking effects belong to the worker. An entry can also name a name of a project module, such as a registry a pass fills (`pkg.tables.REGISTRY`, or `pkg.tables.*`): its reads through the module object or an import and its loads in the module's own functions and lambdas count ([Names of a project module in read entries](contracts/effects.md#names-of-a-project-module-in-read-entries)). With `unresolved = "report"` the boundary also reports a read it cannot tell: an attribute of an object of unknown class, or one under a name computed at run time (`getattr(x, name)`, a call of a getter object heki cannot tie to its names, `obj.__dict__[key]`, `vars(obj).pop(key)`, `obj.__dict__.popitem()`).

With `unresolved = "report"`, a write or a read on an object of unknown class, or under a name computed at run time, is allowed when the allowances name it for every class it may be of, since it is then no forbidden access whatever the object is: `allow-writes = ["*.updated_at"]` allows `thing.updated_at = now` of an unannotated `thing` for every class, and `allow-writes = ["Model.updated_at"]` allows it where only `Model` entries name `updated_at` (`forbid-writes = ["Model.*"]`), not where `Other.*` names it too. Several allowances may cover the classes together. A name computed at run time (`setattr(model, name, v)`, `getattr(x, name)`) needs an allowance naming every attribute of each class (`Model.*`). `allow-reads` covers reads the same way (heuristic, contract).

A scope passing a `Parser` to `def reset_it(x): x.reset()` reaches `Parser.reset` through the helper, even through other helpers that pass the parameter on. heki follows a method called without arguments when the project class and every implementation are known. An allowed helper stops the search. Calls with explicit arguments or an unknown receiver can still be reported with `unresolved = "report"`.

heki follows the argument passed to an unannotated helper parameter, even through other helpers, under either `unresolved` value. When the scope passes a `Parser` to `def read_it(x): return x.results`, the helper reads `Parser.results`. A write to `x.results` is reported once at the call passing the `Parser`. For a boundary that names `Parser.results["locked"]`, a store to `x.results["locked"]` counts and a store to `x.results["other"]` does not. When the boundary also names `Parser.results`, heki reports the first store only under the entry and the second under the attribute. When the calls pass the helper several objects and several keys, heki judges each key with the object the same calls pass beside it, also when one call passes the key and its caller the object, so a key passed only beside a new object is part of constructing that object. A helper parameter annotated with a union of classes (`x: Extras | Cache`) writes, under each key, only the member the object passed beside the key is when heki knows its class (a module-level instance, a parameter annotated with one class): a `Cache` passed with `"init"` writes no `Extras.values["init"]` when `Extras` and `Cache` are classes, not protocols, and no project class derives from both. With `unresolved = "report"`, a call passing an object of unknown class is checked separately, including whether the write constructs a new object, and the setting adds only those reports (`EFF201`, heuristic, contract).

A call of a decorated function hands the definition its arguments only when every decorator passes them on as the call wrote them: `staticmethod`, `classmethod`, `functools.cache`, `functools.lru_cache`, `contextlib.contextmanager`, Django's `transaction.atomic` (bare or called with its options, `atomic(using="replica")`), a decorator the catalog knows to run the function on a worker (`sync_to_async`), a span of an OpenTelemetry tracer a module global holds (`@tracer.start_as_current_span("upsert")` after `tracer = trace.get_tracer(__name__)`, here or in the module it is imported from), a `contextmanager` function of the project applied with a call (`@traced("upsert")`, whose manager runs the function with the call's arguments), an instance of a project `contextlib.ContextDecorator` subclass that defines no `__call__` of its own (`@timed()`), and a project decorator returning the function itself or a function defined in it that calls the function only as `fn(*args, **kwargs)` (after its own positional parameters, as `fn(self, *args, **kwargs)`), also made by a factory (`@retry(times=3)`). Any other decorator, a library's included, may pass other arguments (`fn(Session(), *args, **kwargs)`, a wrapper that changes `kwargs` or takes a keyword-only parameter of its own), so heki binds none of the call's arguments to the parameters: each parameter is of unknown class there (`EFF201`, heuristic, contract), and a constant argument switches off no branch of the definition (`notify=False` against `if notify:`, `EFF102`).

A write under a name that is a parameter of the function writing (`setattr(self, key, v)`, `self.__dict__[key] = v`, `del self.__dict__[key]`) writes the attribute each string constant the followed calls pass for it names, by position or keyword, also through helpers that hand the name on, with the object the same calls pass beside the name: on `self` of a method, that attribute of the class, and on an object of unknown class, that attribute by name. A parameter annotated with a `Literal` of strings names those attributes. A name heki cannot read stays a write under a name computed at run time, and the report names the class when the object is an instance of a project class or its class object. A module read from `sys.modules` (or any value typed `types.ModuleType`) is a module heki may not name, so a write on it writes no class attribute: under a constant or `Literal` name it may write that name of any module, as a change in place of the container that name holds does (`sys.modules[name].REGISTRY.append(p)`), and under a name heki cannot read it may write any name of any module. Such writes match only namespace targets (`pkg.m.X`, `pkg.m.*`), under `EFF201` and `MUT205`. `sys.modules[__name__]` is the module itself, so a write through it writes that module's names. A project subclass of `ModuleType` is written as that class. Only a store that names `modules` (on `sys`, on an object of unknown class, or on a module value) may rebind `sys.modules`. A store under a name computed at run time does not, since real code does not rebind it that way. A store through a project class object (`Client.send = f`, `setattr(Client, "send", f)`, `del Client.send`) is a write of the class attribute, as a change in place of the container it holds is (`Client.ITEMS.append(x)`) (`EFF201`, heuristic, contract).

The boundary follows a function a worker runs like a call of it, since what the function does still happens, on another thread or process: `pool.submit(step.execute, x)`, `executor.map(f, xs)`, `loop.run_in_executor(None, f)`, `asyncio.to_thread(f)`, `anyio.to_thread.run_sync(f)`, and a call of a function `@sync_to_async` decorates (heuristic, contract). What the function writes, changes of its arguments, reads, calls, and its I/O count for the scope. Its blocking calls (`blocking`, `blocking-net`, `sleep`, ...) do not: they make the worker's thread wait, not the scope's. A process worker (`ProcessPoolExecutor`, `anyio.to_process.run_sync`) works on copies of its arguments and on module state of its own process, so what it writes and changes stays there and does not count either; what it runs (its reads, calls, I/O, and environment reads) does. `asyncio.to_thread(f)`, the `run_sync` APIs, and a call of a decorated function return a coroutine that starts the worker only once it runs: a scope that builds it without awaiting it, or only returns it, starts no worker, so `f` is not searched there, while one awaited, gathered (`asyncio.gather`), or made a task is. A pool's `submit` and `map` and `loop.run_in_executor` start the worker at the call. With `unresolved = "report"`, a function handed to a worker or to a builtin that calls it (`map(f, xs)`, `xs.sort(key=f)`) that heki resolves to no function is a call the boundary cannot judge, and `allow-calls` naming the worker function stops the search there.

A call that heki resolves to many functions, such as one through a table of more than eight entries, is judged by `allow-calls` when the list names every function it may reach. The call no longer stays unresolved past the candidate limit.

An `allow-calls`, `allow-writes`, or `allow-reads` entry can say why it is allowed: list it in a [group with a `reason`](contracts/governance.md#reasons-for-allowances). With [`unused-allowances`](contracts/governance.md#unused-allowances) on the boundary, `heki check` over the whole project reports each of these entries that allowed no effect the boundary would report without them.

## 📸 Public API effect changes across pull requests

A change in what a public function does is worth a review even when no rule fires: it starts changing an argument, or doing network I/O. With `MUT103` ([`summary-effect-regression`](rules/summary-effect-regression.md), heuristic, opt-in) enabled in the configuration, `heki snapshot` saves the effect summaries of the project's public functions (what its packages export and the methods of their exported classes, as [Effect snapshots](adoption.md#effect-snapshots-mut103) defines them), and `MUT103` reports each function that gained an effect since.

```toml
[tool.heki.lint]
extend-select = ["MUT103"]
```

```console
$ heki snapshot --write    # writes .heki-summary-snapshot.json
```

Commit the file. Later, `total` starts to sort its argument, and so does `checkout`, which calls it:

```console
$ heki check --select MUT103 --fail-on warning
app/billing.py:1:1: MUT103 (summary-effect-regression) [warning, heuristic] `total` gained side effects since the summary snapshot: mutates parameter `prices`
  |
1 | def total(prices: list[int]) -> int:
  | ^
  = help: if the change is intended, refresh the snapshot with `heki snapshot --write`

app/billing.py:6:1: MUT103 (summary-effect-regression) [warning, heuristic] `checkout` gained side effects since the summary snapshot: mutates parameter `prices`
  |
6 | def checkout(prices: list[int]) -> int:
  | ^
  = help: if the change is intended, refresh the snapshot with `heki snapshot --write`

Checked 2 file(s) (4 function(s)) with 1 rule(s) for changes to objects other code holds: no errors, 2 warning(s) (2 heuristic).
```

The run exits with code 1. When the new effect is intended, refresh the snapshot in the same pull request, so the diff of the JSON file shows reviewers what changed. A pull request can also be compared with a snapshot of its base branch, with `heki check --snapshot PATH`. [Effect snapshots](adoption.md#effect-snapshots-mut103) has both workflows.

## 🖨️ Writes to the output

A warning, a log record, `print` and a printed traceback write to the program's output. A `write` call on `sys.stdout` or `sys.stderr` resolves through the stream class the stub declares, a blocking write. The ecosystem catalog gives these calls the effect `output` (`warnings.warn`, the `logging` functions and the members of `logging.Logger` and `logging.LoggerAdapter`, `pprint.pprint`, `traceback.print_exc`, ...). An [`effect-boundaries`](contracts/effects.md#effect-boundaries) contract that forbids `io` or `pure` reports it. `heki inspect` (experimental) shows it with the call chain, and a function that writes to the output is not pure: its verdict is `impure` with the reason `output`, since calling it twice writes twice.

```text
$ heki inspect app.jobs.retry_later
retry_later  (app.jobs)
  impure: output
    output  app/jobs.py:6 warnings.warn

effects
  output (called), directly, whenever it runs
```

`heki check` computes the effect only for such a contract, and `heki snapshot` leaves it out, so `MUT103` does not report a function that starts to log. A library function can be given the effect with `[[tool.heki.ecosystem]]` and `effects = ["output"]` ([Configuration](configuration.md)).

## 🚀 Processes and threads a function starts

A function that starts a child process or a thread leaves something running beside it. The start is a fact of the function and of every function calling it, as an effect is:

```python
# app/runner.py
import subprocess
import sys
import threading


def start(module: str) -> tuple[subprocess.Popen[str], list[str]]:
    process = subprocess.Popen([sys.executable, "-m", module], stdout=subprocess.PIPE, text=True)
    lines: list[str] = []
    threading.Thread(target=lambda: lines.extend(process.stdout), daemon=True).start()
    return process, lines
```

```text
$ heki inspect app.runner.start
start  (app.runner)
  app/runner.py:6-10  function
  impure: thread_start, subprocess
    thread_start  app/runner.py:9 Thread.start
    subprocess    app/runner.py:7 subprocess.Popen
...
starts
  process (called), directly, argv [sys.executable, "-m", module], returned as result[0]
    app/runner.py:7     subprocess.Popen
  thread (called), directly, target lambda: lines.extend(process.stdout), not ended
    app/runner.py:9     Thread.start
```

Each start names the library call, what the call hands the party (`argv`, `env`, `cwd`, or the `target` a thread runs) and what the function making the call does with the object ending the party: the `wait`, `communicate`, `join` or `shutdown` calls on it, the end of a `with` over it, a return (`result`, or `result[0]` for the first item of a returned tuple), or an attribute keeping it. A caller of `start` lists the same starts with the calls down to them. The verdict is `impure` with the reason `process_start`, `thread_start` or `task_start`, or `subprocess` for a call that also counts as one.

The catalog's `[[starts]]` rows list the calls that start one: `subprocess.Popen` and the calls that run a process and wait for it (`subprocess.run`, `os.system`, ...), `asyncio.create_subprocess_exec`, `os.fork`, `os.exec*`, `os.spawn*`, `os.posix_spawn`, `multiprocessing.Process.start`, `multiprocessing.Pool`, `multiprocessing.Manager`, `threading.Thread.start`, `threading.Timer.start`, the `submit` and `map` of the executors, `asyncio.to_thread`, and the calls that start a background task (`asyncio.create_task`, `asyncio.TaskGroup.create_task`, the `start_soon` of AnyIO and Trio, `BackgroundTasks.add_task`), whose party is `task`. An `effect-boundaries` contract that forbids `spawns` or `pure` reports a start. `DATA105` reads where the calls that wait hand back the party's output (`subprocess.run(...).stdout`, `subprocess.check_output(...)`) to follow the pathnames git lists there. `heki check` computes the starts only for such a contract, and `heki snapshot` leaves them out.

## 👉 Next steps

- [Configuration: effect-boundaries](contracts/effects.md#effect-boundaries) lists every key and `forbid` token.
- [Adopting heki in a code base](adoption.md) shows how to start with a baseline, and has the [blocking and database-write contracts of a web service](adoption.md#an-async-web-or-database-service) to copy.
- `heki inspect app.render.render_page` (experimental) shows what one function reaches, with the call chains. See [Coding agents](coding-agents.md#what-a-function-does-heki-inspect-experimental).
- [State Ownership and Mutation](ownership.md) covers the contracts about who may change, read, or call a thing, and the rules for borrowed, shared, and single-use values.
