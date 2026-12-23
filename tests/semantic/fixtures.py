"""Semantic regression fixtures.

Each fixture documents expected `heki` diagnostics (TP) and mandatory non-diagnostics (TN)
for Milestones M4-M6.
"""
from __future__ import annotations

import asyncio
from collections import Counter
from collections.abc import Iterator, Sequence
from concurrent.futures import ThreadPoolExecutor
from contextlib import ContextDecorator
from functools import cached_property, lru_cache, wraps
from operator import attrgetter, itemgetter
import os
import sqlite3
import subprocess
import sys
import threading
import time
from typing import TYPE_CHECKING, overload

from django.db import transaction
from pydantic import BaseModel, field_validator
from tenacity import retry
from vendor import audited


# ==============================================================================
# MUT101: @cached_property dependent attribute mutated without invalidation
# ==============================================================================
class StaleCacheTP:
    def __init__(self, raw: dict[str, int]) -> None:
        self.raw_obj = raw

    @cached_property
    def keys_snapshot(self) -> tuple[str, ...]:
        return tuple(self.raw_obj.keys())

    def replace_raw(self, new_raw: dict[str, int]) -> None:
        # EXPECT: MUT101 (no `del self.keys_snapshot` or `self.__dict__.pop(...)`)
        self.raw_obj = new_raw


class DisjointKeysAndTwoPhaseInitTN:
    def __init__(self) -> None:
        self.params: dict[str, str] = {}
        self._cache: dict[str, int] = {}

    def _configure_defaults(self) -> None:
        # MUST NOT report MUT101: 2-phase init helper
        self.params["outtmpl"] = "default"

    @cached_property
    def output_template(self) -> str:
        return self.params["outtmpl"]

    def set_proxy(self, url: str) -> None:
        # MUST NOT report MUT101: disjoint constant dict key (`proxy` != `outtmpl`)
        self.params["proxy"] = url

    def memoize(self, k: str, v: int) -> None:
        # MUST NOT report MUT101: memo dict write
        self._cache[k] = v


class UntypedHeaders:
    def __init__(self, headers) -> None:
        self.headers = headers

    @cached_property
    def content_type(self) -> object:
        return self.headers.get("Content-Type")

    def force_json(self) -> None:
        # EXPECT: MUT101 (an untyped mapping may be case-insensitive and hold the same entry)
        self.headers["content-type"] = "application/json"


class KeywordOptions:
    def __init__(self, **options) -> None:
        self.options = options

    @cached_property
    def timeout(self) -> object:
        return self.options.get("timeout")

    def set_retries(self, retries: int) -> None:
        # MUST NOT report MUT101: `**options` is a dict whose `get` reads only `timeout`
        self.options["retries"] = retries


class FilteredKeyStores:
    def __init__(self) -> None:
        self._blobs: dict[str, int] = {"head": 0}

    @cached_property
    def head(self) -> int:
        return self._blobs["head"]

    def zero_head(self) -> None:
        # EXPECT: MUT101 (a key store that may replace a falsy item under `head`)
        self._blobs["head"] = 0

    def fill_after_call(self, paths: list[str]) -> None:
        wanted = [p for p in paths if p not in self._blobs]
        self.zero_head()
        for p in wanted:
            if not self._blobs.get(p):
                # EXPECT: MUT101 (the call handed `self` may put a falsy item under a filtered key)
                self._blobs[p] = 1

    def fill_after_store(self, paths: list[str]) -> None:
        wanted = [p for p in paths if p not in self._blobs]
        self._blobs.setdefault("head", 0)
        for p in wanted:
            if not self._blobs.get(p):
                # EXPECT: MUT101 (another write of the dict between the filter and the store)
                self._blobs[p] = 1

    def fill_filtered(self, paths: list[str]) -> None:
        wanted = [p for p in paths if p not in self._blobs]
        print(len(paths))
        for p in wanted:
            if self._blobs.get(p) is None:
                # MUST NOT report MUT101: the call is not handed the owner, `not in` found the key missing
                self._blobs[p] = 1

    def fill_after_early_store(self, paths: list[str]) -> None:
        self._blobs.setdefault("head", 0)
        wanted = [p for p in paths if p not in self._blobs]
        for p in wanted:
            if not self._blobs.get(p):
                # MUST NOT report MUT101: the other write comes before the filter, which sees it
                self._blobs[p] = 1


class RemovalLoops:
    @cached_property
    def is_running(self) -> bool:
        return self.state == "run"

    def reset_and_restore(self, state: str) -> None:
        for attr in ("is_running",):
            self.__dict__.pop(attr, None)
            self.__dict__[attr] = False
        # EXPECT: MUT101 (the loop stores the entry again, so it holds a value of the old state)
        self.state = state

    def reset_only(self, state: str) -> None:
        for attr in ("is_running",):
            self.__dict__.pop(attr, None)
        # MUST NOT report MUT101: the loop clears the entry and nothing stores it again
        self.state = state

    def reset_and_update(self, state: str) -> None:
        for attr in ("is_running",):
            self.__dict__.pop(attr, None)
            self.__dict__.update(is_running=False)
        # EXPECT: MUT101 (`update` stores the entry again under its keyword)
        self.state = state

    def reset_and_stamp(self, state: str) -> None:
        for attr in ("is_running",):
            self.__dict__.pop(attr, None)
            self.__dict__.update(stamp=1)
        # MUST NOT report MUT101: `update` stores only another entry, so the loop still clears it
        self.state = state

    def reset_and_read(self, state: str) -> None:
        for attr in ("is_running",):
            self.__dict__.pop(attr, None)
            self.__dict__.update(stamp=getattr(self, attr))
        # EXPECT: MUT101 (reading the property for the update fills its cache again)
        self.state = state

    def reset_and_copy(self, state: str) -> None:
        for attr in ("is_running",):
            self.__dict__.pop(attr, None)
            self.__dict__.update({"stamp": self.state}.items())
        # MUST NOT report MUT101: the pairs store only the stamp
        self.state = state


class Reloaded:
    def __init__(self, path: str, extra: dict[str, str]) -> None:
        self.path = path
        self.extra = extra

    @cached_property
    def config(self) -> str:
        return "loaded:" + self.path

    def set_path(self, path: str) -> None:
        # EXPECT: MUT101 (the cached config keeps the old path)
        self.path = path

    def merge(self, path: str) -> None:
        self.__dict__.pop("config", None)
        self.__dict__.update(self.extra)
        # EXPECT: MUT101 (`update` may store the entry again under a key of `extra`)
        self.path = path

    def stamp(self, path: str) -> None:
        self.__dict__.pop("config", None)
        self.__dict__.update(stamp=1)
        # MUST NOT report MUT101: `update` stores only another entry, so the entry stays removed
        self.path = path

    def reload(self) -> str:
        self.__dict__.pop("config", None)
        # MUST NOT report MUT111: the pop makes the getter run again at the read
        return self.config

    def reload_checked(self) -> str:
        self.__dict__.pop("config", None)
        if self.config:
            # MUST NOT report MUT111: the read above computed the value just now
            return self.config
        return ""

    def _apply_overrides(self) -> None:
        # EXPECT: MUT111 (`set_path` can leave the value read here stale)
        if "override" in self.config:
            # EXPECT: MUT101 (`reload_overridden` calls it holding the value it computed again)
            self.path = self.path + ".override"

    def reload_overridden(self) -> tuple[str, str]:
        self.__dict__.pop("config", None)
        first = self.config
        self._apply_overrides()
        # EXPECT: MUT111 (`_apply_overrides` read the value, then changed the path it came from)
        return first, self.config

    def reload_overridden_checked(self) -> tuple[str, str]:
        self.__dict__.pop("config", None)
        first = self.config
        self._apply_overrides()
        self.__dict__.pop("config", None)
        # MUST NOT report MUT111: the pop after the call makes the getter run again
        return first, self.config


def logged(method):
    @wraps(method)
    def wrapper(self):
        return method(self)

    return wrapper


class Refreshed:
    def __init__(self, path: str) -> None:
        self.path = path
        self.loaded = False

    @cached_property
    def config(self) -> str:
        return "loaded:" + self.path

    def set_path(self, path: str) -> None:
        # EXPECT: MUT101 (the cached config keeps the old path)
        self.path = path

    def refresh(self) -> str:
        self.__dict__.pop("config", None)
        return self.config

    def moved(self, path: str) -> str:
        self.refresh()
        self.set_path(path)
        # EXPECT: MUT111 (`refresh` computed the value again, then `set_path` changed the path)
        return self.config

    def refreshed(self) -> str:
        self.refresh()
        # MUST NOT report MUT111: `refresh` computed the value just now
        return self.config

    def _load(self, path: str) -> None:
        # MUST NOT report MUT101: its caller removes the entry after the call
        self.path = path

    def switch(self, path: str) -> None:
        self._load(path)
        self.__dict__.pop("config", None)
        _ = self.config
        self.loaded = True

    @logged
    def _drop(self) -> None:
        self.__dict__.pop("config", None)

    def reset(self) -> None:
        self._drop()

    def reset_all(self) -> None:
        self.reset()
        self.__dict__.pop("config", None)

    def fresh(self) -> str:
        self.reset()
        # EXPECT: MUT111 (heki cannot tell whether the decorated `_drop` removes the entry)
        return self.config

    def fresh_all(self) -> str:
        self.reset_all()
        # MUST NOT report MUT111: `reset_all` removes the entry after the call heki cannot follow
        return self.config

    def _seed(self, value: str) -> None:
        self.__dict__["config"] = value

    def reload(self, value: str | None) -> None:
        self.__dict__.pop("config", None)
        if value is not None:
            self._seed(value)

    def reloaded(self, value: str | None) -> str:
        self.reload(value)
        # EXPECT: MUT111 (`reload` may leave the value `_seed` stored, which no getter computed)
        return self.config

    def _clear(self) -> None:
        self.__dict__.pop("config", None)

    def reload_cleared(self, value: str | None) -> None:
        self.__dict__.pop("config", None)
        if value is not None:
            self._clear()

    def cleared(self, value: str | None) -> str:
        self.reload_cleared(value)
        # MUST NOT report MUT111: `reload_cleared` removes the entry on every path
        return self.config

    def reload_if(self, force: bool) -> str:
        if force:
            self.__dict__.pop("config", None)
        # EXPECT: MUT111 (where `force` is false the value `set_path` left stale is still there)
        return self.config

    def fresh_if(self, force: bool) -> str:
        self.reload_if(force)
        # EXPECT: MUT111 (`reload_if` returns with the value from before where `force` is false)
        return self.config

    def reload_by_name(self) -> str:
        self.__dict__.pop("config", None)
        # MUST NOT report MUT111: `getattr` runs the getter after the pop, as `self.config` does
        return getattr(self, "config")



def show_config(holder: Handed) -> None:
    print(holder.path)


class Handed:
    def __init__(self, path: str, source: str) -> None:
        self.path = path
        self.source = source

    @cached_property
    def config(self) -> str:
        return "loaded:" + self.path

    def set_path(self, path: str) -> None:
        # EXPECT: MUT101 (the cached config keeps the old path)
        self.path = path

    def shown(self, path: str | None) -> None:
        if path is None:
            show_config(self)
        else:
            self.path = path
            self.__dict__.pop("config", None)

    def stale(self, path: str | None) -> str:
        self.shown(path)
        # EXPECT: MUT111 (`show_config` keeps the value `set_path` left stale)
        return self.config

    def _load(self) -> None:
        self.__dict__.pop("config", None)
        with open(self.source) as f:
            self.path = f.read()

    def load(self) -> None:
        try:
            self._load()
        except OSError:
            # MUST NOT report MUT101: `_load` removes the entry before anything in it can raise
            self.path = "default"

    def loaded(self) -> str:
        self.load()
        # MUST NOT report MUT111: `load` removes the entry on every path
        return self.config

    def _load_late(self) -> None:
        with open(self.source) as f:
            self.path = f.read()
        self.__dict__.pop("config", None)

    def load_late(self) -> None:
        try:
            self._load_late()
        except OSError:
            # EXPECT: MUT101 (opening the file may fail before `_load_late` removes the entry)
            self.path = "default"

    def loaded_late(self) -> str:
        self.load_late()
        # EXPECT: MUT111 (`load_late` returns with the value from before where opening failed)
        return self.config

    if TYPE_CHECKING:
        def reset(self, *, path: str) -> None: ...
    else:
        def reset(self, **options: str) -> None:
            self.__dict__.update(options)
            self.__dict__.pop("config", None)

    def replaced(self, path: str) -> str:
        self.reset(path=path)
        # MUST NOT report MUT111: the stub under `TYPE_CHECKING` never runs
        return self.config

    def reset_by_helper(self) -> None:
        drop_config(self)

    def fresh_by_helper(self) -> str:
        self.reset_by_helper()
        # MUST NOT report MUT111: `drop_config` removes the entry of the instance it is handed
        return self.config

    def fresh_by_name(self) -> str:
        drop_config(self, "config")
        # MUST NOT report MUT111: the call passes the name `drop_config` removes the entry under
        return self.config

    def fresh_if_forced(self, force: bool) -> str:
        drop_config_if(self, force)
        # EXPECT: MUT111 (where `force` is false the value `set_path` left stale is still there)
        return self.config


def drop_config(holder: Handed, name: str = "config") -> None:
    holder.__dict__.pop(name, None)


def drop_config_if(holder: Handed, force: bool) -> None:
    if force:
        holder.__dict__.pop("config", None)


def drop_settings(holder: Dropped, *, force: bool = False) -> None:
    if force:
        holder.__dict__.pop("settings", None)


class Dropped:
    def __init__(self, path: str) -> None:
        self.path = path

    @cached_property
    def settings(self) -> str:
        return "loaded:" + self.path

    def _set_path(self, path: str) -> None:
        # EXPECT: MUT101 (`update` keeps the cached settings where `drop_settings` keeps them)
        self.path = path

    def update(self, path: str | None, force: bool = False) -> None:
        self._set_path(path or "")
        if path is None:
            self.__dict__.pop("settings", None)
        else:
            drop_settings(self, force=force)

    def _rename(self, path: str) -> None:
        # MUST NOT report MUT101: `rename` removes the entry after `drop_settings` on every path
        self.path = path

    def rename(self, path: str) -> None:
        self._rename(path)
        drop_settings(self)
        self.__dict__.pop("settings", None)


class Platformed:
    def __init__(self, path: str) -> None:
        self.path = path

    @cached_property
    def settings(self) -> str:
        return "loaded:" + self.path

    if sys.platform == "win32":
        def refresh(self) -> None:
            raise NotImplementedError("no reload on Windows")
    else:
        def refresh(self) -> None:
            self.__dict__.pop("settings", None)

    def reload(self) -> None:
        try:
            self.refresh()
        except NotImplementedError:
            # EXPECT: MUT101 (the definition that only raises leaves the cached settings in place)
            self.path = "fallback"

    @property
    def default_path(self) -> str:
        with open("settings.path") as f:
            return f.read().strip()

    def load(self) -> None:
        self.__dict__.pop("settings", None)
        try:
            path = self.default_path
        except OSError:
            # MUST NOT report MUT101: the settings are gone before the getter can raise
            self.path = "fallback"
            return
        self.path = path


class Invalidated:
    def __init__(self, path: str) -> None:
        self.path = path

    @cached_property
    def config(self) -> str:
        return "loaded:" + self.path

    def maybe_clear(self, force: bool) -> None:
        if force:
            self.__dict__.pop("config", None)

    def reset(self) -> None:
        self.__dict__.pop("config", None)

    def set_path(self, path: str) -> None:
        try:
            del self.config
        except AttributeError:
            pass
        # MUST NOT report MUT101: the handler runs only when the instance held no value
        self.path = path

    def rename(self, path: str) -> None:
        # MUST NOT report MUT101: `reset` removes the entry whenever it returns
        self.path = path
        self.reset()

    def move(self, path: str) -> None:
        # EXPECT: MUT101 (`maybe_clear` removes the entry only when forced)
        self.path = path
        self.maybe_clear(False)

    def relocate(self, path: str) -> None:
        # MUST NOT report MUT101: where the test fails the instance holds no value
        self.path = path
        if "config" in self.__dict__:
            delattr(self, "config")

    def shift(self, path: str, force: bool) -> None:
        # EXPECT: MUT101 (`delattr` removes the entry only when forced)
        self.path = path
        if force:
            delattr(self, "config")

    def reloaded(self) -> str:
        self.reset()
        # MUST NOT report MUT111: `reset` removes the entry, so the read computes it again
        return self.config

    def maybe_reloaded(self, force: bool) -> str:
        self.maybe_clear(force)
        # EXPECT: MUT111 (`maybe_clear` removes the entry only when forced)
        return self.config


class ModelMixin:
    @cached_property
    def has_model(self) -> bool:
        return getattr(self, "model", None) is not None


class NoModelView(ModelMixin):
    model = None

    def __init__(self, source: dict[str, object]) -> None:
        self.source = source

    def set_source(self, source: dict[str, object]) -> None:
        # MUST NOT report MUT101: `model = None` hides the `model` property of a sibling class
        self.source = source


class SourceModelView(ModelMixin):
    def __init__(self, source: dict[str, object]) -> None:
        self.source = source

    @property
    def model(self) -> object:
        return self.source.get("model")

    def set_source(self, source: dict[str, object]) -> None:
        # EXPECT: MUT101 (the instance's own `model` property reads the attribute)
        self.source = source


class SourceReader:
    source: dict[str, object]

    def read(self) -> dict[str, object]:
        return self.source


read_source = SourceReader.read


class SourceMixin:
    @cached_property
    def size(self) -> int:
        return len(self.read())


class InstalledReadView(SourceMixin):
    read = read_source

    def __init__(self, source: dict[str, object]) -> None:
        self.source = source

    def set_source(self, source: dict[str, object]) -> None:
        # EXPECT: MUT101 (the method the class installs as `read` reads the attribute)
        self.source = source


class OwnReadView(SourceMixin):
    def __init__(self, source: dict[str, object]) -> None:
        self.source = source

    def read(self) -> dict[str, object]:
        return {}

    def set_source(self, source: dict[str, object]) -> None:
        # MUST NOT report MUT101: the class's own `read` reads nothing, a sibling installs the other
        self.source = source


class SearchListing:
    def __init__(self, query: str) -> None:
        self.query = query

    @cached_property
    def is_searchable(self) -> bool:
        return bool(self.query)


class AlwaysSearchableMixin:
    is_searchable = True


class AlwaysSearchableListing(AlwaysSearchableMixin, SearchListing):
    def set_query(self, query: str) -> None:
        # MUST NOT report MUT101: the mixin's class attribute replaces the cached property
        self.query = query


class QueryListing(SearchListing):
    def set_query(self, query: str) -> None:
        # EXPECT: MUT101 (the instance runs the cached property, which reads the attribute)
        self.query = query


class MaybeSearchableMixin:
    if os.environ.get("SEARCH"):
        is_searchable = True


class MaybeSearchableListing(MaybeSearchableMixin, SearchListing):
    def set_query(self, query: str) -> None:
        # EXPECT: MUT101 (the mixin binds the class attribute on one path only)
        self.query = query

    def show(self) -> bool:
        # EXPECT: MUT111 (the reader can still use the cached value)
        return self.is_searchable


class EitherSearchableMixin:
    if os.environ.get("SEARCH"):
        is_searchable = True
    else:
        is_searchable = False


class EitherSearchableListing(EitherSearchableMixin, SearchListing):
    def set_query(self, query: str) -> None:
        # MUST NOT report MUT101: the mixin binds the class attribute on both paths
        self.query = query

    def show(self) -> bool:
        # MUST NOT report MUT111: both paths replace the getter
        return self.is_searchable


class CountedListing:
    def __init__(self, query: str) -> None:
        self.query = query

    @cached_property
    def count(self) -> int:
        return len(self.term)

    @property
    def term(self) -> str:
        return self.query


class FixedCount:
    if os.environ.get("SEARCH"):
        count = 0
    else:
        term = ""


class FixedCountListing(FixedCount, CountedListing):
    def set_query(self, query: str) -> None:
        # MUST NOT report MUT101: every path replaces count or term
        self.query = query

    def show(self) -> int:
        # MUST NOT report MUT111: count never reads the changed query
        return self.count


class ParentCount(CountedListing):
    @cached_property
    def count(self) -> int:
        return len(super().term)


class ParentCountListing(FixedCount, ParentCount):
    def set_query(self, query: str) -> None:
        # EXPECT: MUT101 (super starts after ParentCount and skips the mixin)
        self.query = query

    def show(self) -> int:
        # EXPECT: MUT111 (the parent getter reads the query on the branch binding term)
        return self.count


class OptionalCount:
    if os.environ.get("SEARCH"):
        count = 0
        term = ""


class OptionalCountListing(OptionalCount, CountedListing):
    def set_query(self, query: str) -> None:
        # EXPECT: MUT101 (the branch can leave both getters in place)
        self.query = query

    def show(self) -> int:
        # EXPECT: MUT111 (count still depends on the changed query on that path)
        return self.count


class OverloadedReset:
    def __init__(self, items: list[int]) -> None:
        self.items = items

    @cached_property
    def size(self) -> int:
        return len(self.items)

    @overload
    def reset(self, items: list[int]) -> None: ...
    @overload
    def reset(self, items: tuple[int, ...]) -> None: ...
    def reset(self, items):
        # EXPECT: MUT101 (the implementation after the signatures rebinds the input)
        self.items = list(items)

    def show(self) -> int:
        # EXPECT: MUT111 (the implementation can leave the size stale)
        return self.size


class OverloadedRefresh:
    def __init__(self, items: list[int]) -> None:
        self.items = items

    @cached_property
    def size(self) -> int:
        return len(self.items)

    @overload
    def refresh(self, items: list[int]) -> None: ...
    @overload
    def refresh(self, items: tuple[int, ...]) -> None: ...
    def refresh(self, items):
        # MUST NOT report MUT101: the implementation invalidates the size after the write
        self.items = list(items)
        self.__dict__.pop("size", None)

    def show(self) -> int:
        # MUST NOT report MUT111: no definition that runs leaves the size stale
        return self.size


# ==============================================================================
# MUT107: an attribute `__hash__` reads changed outside initialization
# ==============================================================================
class HashedFields:
    def __init__(self) -> None:
        self._fields: dict[str, int] = {}

    def __hash__(self) -> int:
        return hash(self.key())

    def key(self) -> int:
        return self._fields["id"]


class HashedById(HashedFields):
    def key(self) -> int:
        return self._fields["id"]

    def add(self, key: str, value: int) -> None:
        if key not in self._fields:
            # MUST NOT report MUT107: the inherited hash reads by item through this class's key
            self._fields[key] = value


class HashedItems(HashedFields):
    def key(self) -> int:
        return len(self._fields)

    def add(self, key: str, value: int) -> None:
        if key not in self._fields:
            # EXPECT: MUT107 (the inherited hash reads the length through this class's key)
            self._fields[key] = value


class HashedLookup(HashedFields):
    def key(self) -> int:
        return self._fields.get("id", 0)

    def add_color(self) -> None:
        # MUST NOT report MUT107: only a different key contributes to the hash
        self._fields.setdefault("color", 1)

    def add_id(self) -> None:
        # EXPECT: MUT107 (the hash can use the default before the key is added)
        self._fields.setdefault("id", 1)


class HashedCounts:
    def __init__(self) -> None:
        self.counts = Counter()

    def __hash__(self) -> int:
        return hash(itemgetter("id")(self.counts))

    def fill(self) -> None:
        # EXPECT: MUT107 (a missing key gave zero, and the insert changes its count)
        self.counts.setdefault("id", 1)


class HashedEntry(HashedFields):
    def key(self) -> int:
        return itemgetter("id")(self._fields)

    def fill(self) -> None:
        # MUST NOT report MUT107: the successful dict lookup found its key
        self._fields.setdefault("other", 1)


class HashedEntryAndSize(HashedFields):
    def key(self) -> int:
        return itemgetter("id")(self._fields) + len(getattr(self, "_fields"))

    def fill(self) -> None:
        # EXPECT: MUT107 (the inserted key can change the length)
        self._fields.setdefault("other", 1)


# ==============================================================================
# MUT201: Declarative Write Ownership
# Targets: Model.fields, Model.meta | Allowed writers: Store.*
# ==============================================================================
class Model:
    def __init__(self) -> None:
        self.fields: list[str] = []
        self.meta: dict[str, list[str]] = {"tags": []}

    @property
    def tags(self) -> list[str]:
        return self.meta["tags"]

    @property
    def tag_copy(self) -> list[str]:
        return list(self.meta["tags"])


class Store:
    def add_field(self, model: Model, name: str) -> None:
        # MUST NOT report MUT201: inside allowed_writers
        model.fields.append(name)


def _sneaky_helper(items: list[str], name: str) -> None:
    items.append(name)


def parser_bad_direct_alias_and_indirect(model: Model) -> None:
    # EXPECT: MUT201 (direct container mutation outside Store)
    model.fields.append("a")
    # EXPECT: MUT201 (local alias mutation)
    alias = model.fields
    alias.append("b")
    # EXPECT: MUT201 (interprocedural helper mutation)
    _sneaky_helper(model.fields, "c")


def parser_bad_entry_through_property(model: Model) -> None:
    # EXPECT: MUT201 (the property returns an entry of `Model.meta`)
    model.tags.append("a")


def parser_entry_copy_through_property(model: Model) -> list[str]:
    tags = model.tag_copy
    # MUST NOT report MUT201: the property returns a copy of the entry
    tags.append("a")
    return tags


def parser_bad_through_the_class_object(model: Model) -> None:
    # EXPECT: MUT201 (a store through the class object writes the class attribute)
    type(model).fields = []


class FieldView:
    def __init__(self, fields: list[str]) -> None:
        self.fields = fields

    def add(self, name: str) -> None:
        # EXPECT: MUT201 (the view holds the list `Model.fields` holds)
        self.fields.append(name)


class FieldCopy:
    def __init__(self, fields: list[str]) -> None:
        self.fields = list(fields)

    def add(self, name: str) -> None:
        # MUST NOT report MUT201: the copy holds a list of its own
        self.fields.append(name)


def parser_views(model: Model) -> tuple[FieldView, FieldCopy]:
    return FieldView(model.fields), FieldCopy(model.fields)


# ==============================================================================
# MUT114: @lru_cache result shared mutation
# ==============================================================================
@lru_cache(maxsize=32)
def get_shared_schema(name: str) -> dict[str, list[str]]:
    return {"fields": [name]}


def caller_corrupts_shared_cache() -> None:
    schema = get_shared_schema("user")
    # EXPECT: MUT114 (mutates shared cached return value)
    schema["fields"].append("corrupted")


def copy_under_flag_tn(preview: bool) -> dict[str, list[str]]:
    schema = dict(get_shared_schema("user")) if preview else get_shared_schema("user")
    if preview:
        # MUST NOT report MUT114: the change runs only where the flag chose the copy
        schema["title"] = []
    return schema


def shared_under_flag_tp(preview: bool) -> dict[str, list[str]]:
    schema = dict(get_shared_schema("user")) if preview else get_shared_schema("user")
    if not preview:
        # EXPECT: MUT114 (the change runs where the flag chose the cached dictionary)
        schema["title"] = []
    return schema


class _Schemas:
    @property
    def shared(self) -> dict[str, list[str]]:
        return get_shared_schema("user")

    @property
    def fresh(self) -> dict[str, list[str]]:
        return {}


@lru_cache(maxsize=None)
def get_declared_schema(name: str) -> dict[str, list[str]]:
    return {name: []}


def declared_schema_top_tp() -> None:
    # EXPECT: MUT114 (changes the shared cached return value)
    # EXPECT: MUT202 (a `readonly-returns` contract names the cached function)
    get_declared_schema("user")["other"] = []


def declared_schema_below_tp() -> None:
    # EXPECT: MUT114 (below the result, which the contract without `deep` leaves out)
    get_declared_schema("user")["user"].append("x")


def declared_schema_copy_tn() -> dict[str, list[str]]:
    schema = dict(get_declared_schema("user"))
    # MUST NOT report MUT202: the top level of a shallow copy is new
    schema["other"] = []
    return schema


def getter_shared_schema_tp(schemas: _Schemas) -> None:
    # EXPECT: MUT114 (the property gives the cached dictionary)
    attrgetter("shared")(schemas).clear()


def getter_fresh_schema_tn(schemas: _Schemas) -> None:
    # MUST NOT report MUT114: the property builds a new dictionary
    attrgetter("fresh")(schemas).clear()


class _CountingRow:
    def __getitem__(self, key: str) -> str:
        self.last = key
        return key


@lru_cache(maxsize=32)
def _shared_row() -> _CountingRow:
    return _CountingRow()


def worker_shared_row_tp(pool: ThreadPoolExecutor) -> None:
    # EXPECT: MUT114 (the thread records the key on the shared row)
    pool.submit(itemgetter("key"), _shared_row())


@lru_cache
def _handlers(event: str) -> list[str]:
    return []


@lru_cache
def _default_handlers(event: str) -> list[str]:
    handlers = []
    handlers.append(event)
    return handlers


def cached_registry_tn(event: str) -> None:
    # MUST NOT report MUT114: callers fill the new empty list the cache keeps
    _handlers(event).append("notify")


def cached_filled_list_tp(event: str) -> None:
    # EXPECT: MUT114 (the function fills the list the cache keeps)
    _default_handlers(event).append("notify")


def worker_fresh_row_tn(pool: ThreadPoolExecutor) -> None:
    # MUST NOT report MUT114: the thread records the key on a new row
    pool.submit(itemgetter("key"), _CountingRow())


class _RowCache:
    def __init__(self) -> None:
        self._cache: dict[str, list[str]] = {}

    def __getitem__(self, key: str) -> list[str]:
        if key not in self._cache:
            self._cache[key] = [key]
        return self._cache[key]


class _NewRows:
    def __getitem__(self, key: str) -> list[str]:
        return [key]


def subscript_cached_row_tp(rows: _RowCache) -> None:
    # EXPECT: MUT114 (`__getitem__` hands out the list its memo keeps for the key)
    rows["user"].append("corrupted")


def subscript_new_row_tn(rows: _NewRows) -> None:
    # MUST NOT report MUT114: `__getitem__` builds a new list for each subscript
    rows["user"].append("extra")


def getter_cached_row_tp(rows: _RowCache) -> None:
    # EXPECT: MUT114 (`itemgetter` runs the `__getitem__` that hands out the kept list)
    itemgetter("user")(rows).append("corrupted")


def getter_new_row_tn(rows: _NewRows) -> None:
    # MUST NOT report MUT114: `itemgetter` runs a `__getitem__` that builds a new list
    itemgetter("user")(rows).append("extra")


class _RowKeys:
    USER = itemgetter("user")


def class_getter_cached_row_tp(rows: _RowCache) -> None:
    # EXPECT: MUT114 (the `itemgetter` the class attribute holds runs the memo `__getitem__`)
    _RowKeys.USER(rows).append("corrupted")


def class_getter_new_row_tn(rows: _NewRows) -> None:
    # MUST NOT report MUT114: the class attribute's `itemgetter` runs a `__getitem__` building a new list
    _RowKeys.USER(rows).append("extra")


class _Labels:
    def __init__(self) -> None:
        self.by_group: dict[str, list[str]] = {}

    def tags(self, group: str) -> list[str]:
        return self.by_group.setdefault(group, [])


class _CachedLabels:
    @lru_cache(maxsize=32)
    def tags(self, group: str) -> list[str]:
        return [group]


def lambda_kept_default_tp(default: _CachedLabels, draft: _Labels, other: _Labels) -> None:
    # EXPECT: MUT114 (`dst` keeps its default, the cached labels, beside `src=`)
    add = lambda dst=default, src=draft: dst.tags("new").extend(src.tags("new"))
    add(src=other)


def lambda_passed_default_tn(draft: _Labels, default: _CachedLabels, other: _CachedLabels) -> None:
    # MUST NOT report MUT114: `dst` keeps its default, the draft, beside `src=`
    add = lambda dst=draft, src=default: dst.tags("new").extend(src.tags("new"))
    add(src=other)


class _Header:
    def __init__(self, text: str) -> None:
        self.text = text

    @lru_cache(maxsize=32)
    def split(self, sep: str) -> list[str]:
        return self.text.split(sep)


class _HeaderRows(Sequence[_Header]):
    def __init__(self, lines: list[str]) -> None:
        self.lines = lines

    def __len__(self) -> int:
        return len(self.lines)

    def __getitem__(self, index: int) -> _Header:
        return _Header(self.lines[index])


def iterated_sequence_item_tp(rows: _HeaderRows) -> None:
    # EXPECT: MUT114 (`Sequence.__iter__` yields what `__getitem__` gives, whose `split` is cached)
    for row in rows:
        row.split(",").append("x")


class _Line(str):
    @lru_cache(maxsize=32)
    def split(self, sep=None, maxsplit=-1) -> list[str]:
        return super().split(sep, maxsplit)


class _LineRows(Sequence[str]):
    def __init__(self, lines: list[str]) -> None:
        self.lines = lines

    def __len__(self) -> int:
        return len(self.lines)

    def __iter__(self) -> Iterator[str]:
        return iter(self.lines)

    def __getitem__(self, index: int) -> _Line:
        return _Line(self.lines[index])


def pattern_iterated_item_tn(lines: _LineRows) -> str:
    # MUST NOT report MUT114: `case [first]` runs `__iter__`, which yields the stored `str`
    match lines:
        case [first]:
            return first.split(",").pop(0)
    return ""


class _CachedCells(Sequence[list[str]]):
    def __init__(self, lines: list[str]) -> None:
        self.lines = lines

    def __len__(self) -> int:
        return len(self.lines)

    @lru_cache(maxsize=32)
    def __getitem__(self, index: int) -> list[str]:
        return self.lines[index].split(",")


class _FreshCells(Sequence[list[str]]):
    def __init__(self, lines: list[str]) -> None:
        self.lines = lines

    def __len__(self) -> int:
        return len(self.lines)

    def __iter__(self) -> Iterator[list[str]]:
        return (line.split(",") for line in self.lines)

    @lru_cache(maxsize=32)
    def __getitem__(self, index: int) -> list[str]:
        return self.lines[index].split(",")


def unpacked_sequence_item_tp(cells: _CachedCells) -> None:
    # EXPECT: MUT114 (`Sequence.__iter__` runs the cached `__getitem__` for each item)
    first, *rest = cells
    first.append("x")


def unpacked_own_iter_item_tn(cells: _FreshCells) -> None:
    # MUST NOT report MUT114: the class's own `__iter__` builds a new list for each item
    first, *rest = cells
    first.append("x")


_NO_HEADER = object()


def sentinel_default_tp(rows: dict[str, _Header]) -> None:
    # EXPECT: MUT114 (past `is not` the value is the stored header, not the sentinel)
    row = rows.get("id", _NO_HEADER)
    if row is not _NO_HEADER:
        row.split(",").append("x")


def sentinel_default_held_tn(rows: dict[str, _Header]) -> None:
    # MUST NOT report MUT114: where `is` holds, the value is the sentinel
    row = rows.get("id", _NO_HEADER)
    if row is _NO_HEADER:
        row.split(",").append("x")


# ==============================================================================
# EFF101: async blocking + OffloadsBlocking wrapper propagation + Popen TN
# ==============================================================================
async def in_thread(fn, *args):
    return await asyncio.to_thread(fn, *args)


def sync_helper_blocks() -> None:
    time.sleep(0.1)


async def handler_indirect_block_tp() -> None:
    # EXPECT: EFF101 (2-hop blocking reach to time.sleep)
    sync_helper_blocks()


async def handler_offloaded_via_wrapper_tn() -> None:
    # MUST NOT report EFF101: `in_thread` propagates `offloads_blocking_params`
    await in_thread(sync_helper_blocks)


async def handler_popen_spawn_tn() -> subprocess.Popen:
    # MUST NOT report EFF101: Popen spawns without blocking (only .wait()/.communicate() block)
    return subprocess.Popen(["true"])


async def handler_wait_after_exit_tn(process: subprocess.Popen) -> None:
    if process.poll() is not None:
        # MUST NOT report EFF101: the child has exited, and `wait()` returns the stored code
        process.wait()


async def handler_wait_while_running_tp(process: subprocess.Popen) -> None:
    if process.poll() is None:
        # EXPECT: EFF101 (the child still runs)
        process.wait()


def timed(fn):
    @wraps(fn)
    def wrapper(*args, **kwargs):
        started = time.monotonic()
        result = fn(*args, **kwargs)
        print(fn.__name__, time.monotonic() - started)
        return result

    return wrapper


@timed
def timed_sleep() -> None:
    time.sleep(0.1)


@retry
def retried_sleep() -> None:
    time.sleep(0.1)


class CheckedName(BaseModel):
    name: str

    @field_validator("name")
    @classmethod
    def check(cls, value: str) -> str:
        time.sleep(0.1)
        return value


async def handler_through_decorators_tp() -> None:
    # EXPECT: EFF101 (the wrapper calls the function on every path)
    timed_sleep()
    # EXPECT: EFF101 (a retry calls the function at least once)
    retried_sleep()


async def handler_model_construction_tp(name: str) -> None:
    # EXPECT: EFF101 (building the model runs the validator of its required field)
    CheckedName(name=name)


async def handler_model_construct_tn(name: str) -> None:
    # MUST NOT report EFF101: `model_construct` validates nothing
    CheckedName.model_construct(name=name)


class RetryJob:
    pass


def sleep_for_retry(job) -> None:
    if isinstance(job, RetryJob):
        time.sleep(0.1)


async def handler_constant_fails_isinstance_tn() -> None:
    # MUST NOT report EFF101: a constant is never an instance of a plain project class
    sleep_for_retry(3)


# ==============================================================================
# EFF102: a client allocated in the loop header runs once; in the body, per item
# ==============================================================================
def _connect_and_list(names: list[str]) -> list[str]:
    import sqlite3

    sqlite3.connect(":memory:").close()
    return names


def connect_once_then_iterate_tn(names: list[str]) -> list[str]:
    out: list[str] = []
    # MUST NOT report EFF102: `for.iter` runs once before the loop body
    for item in _connect_and_list(names):
        out.append(str(item))
    return out


def connect_per_item_tp(names: list[str]) -> list[str]:
    out: list[str] = []
    for item in names:
        # EXPECT: EFF102 (the helper allocates a client on every iteration)
        out.extend(_connect_and_list([item]))
    return out


def _check_row(row: dict[str, str], errors: list[str]) -> None:
    if not row:
        errors.append("empty row")


def _save_row(row: dict[str, str], errors: list[str]) -> None:
    _check_row(row, errors)
    if errors:
        sqlite3.connect(":memory:").close()


def _log_row(row: dict[str, str], errors: list[str]) -> None:
    print(row, len(errors))
    if errors:
        sqlite3.connect(":memory:").close()


def save_checked_rows_tp(rows: list[dict[str, str]]) -> None:
    for row in rows:
        # EXPECT: EFF102 (the helper may fill the list before the test)
        _save_row(row, [])


def log_checked_rows_tn(rows: list[dict[str, str]]) -> None:
    for row in rows:
        # MUST NOT report EFF102: only library calls get the list, which stays empty at the test
        _log_row(row, [])


class _KeptConnection:
    def __init__(self) -> None:
        self._inner = None
        self._outer = None

    def inner(self):
        import sqlite3

        if self._inner is None:
            self._inner = sqlite3.connect(":memory:")
        return self._inner

    def _reset_inner(self) -> None:
        self._inner = None

    def _note(self) -> None:
        print("forced")

    def outer_reset(self, force: bool = False):
        if self._outer is None or force:
            if force:
                self._reset_inner()
            self._outer = self.inner()
        return self._outer

    def outer_note(self, force: bool = False):
        if self._outer is None or force:
            if force:
                self._note()
            self._outer = self.inner()
        return self._outer


def forced_reset_per_item_tp(conn: _KeptConnection, names: list[str]) -> None:
    for _ in names:
        # EXPECT: EFF102 (a helper resets the kept connection, so each forced call connects)
        conn.outer_reset(True)


def forced_note_per_item_tn(conn: _KeptConnection, names: list[str]) -> None:
    for _ in names:
        # MUST NOT report EFF102: the helper resets nothing, the callee keeps its connection
        conn.outer_note(True)


_kept_conn = None
_outer_conn = None


class _ConnHolder:
    _kept_conn = None


_CONN_HOLDER = _ConnHolder()


def _kept_connection():
    import sqlite3

    global _kept_conn
    if _kept_conn is None:
        _kept_conn = sqlite3.connect(":memory:")
    return _kept_conn


def _reset_kept_connection() -> None:
    global _kept_conn
    _kept_conn = None


def _outer_connection(force: bool = False):
    global _outer_conn
    if _outer_conn is None or force:
        if force:
            _reset_kept_connection()
        _outer_conn = _kept_connection()
    return _outer_conn


def _outer_holder_connection(force: bool = False):
    global _outer_conn
    if _outer_conn is None or force:
        if force:
            _CONN_HOLDER._kept_conn = None
        _outer_conn = _kept_connection()
    return _outer_conn


def forced_global_reset_per_item_tp(names: list[str]) -> None:
    for _ in names:
        # EXPECT: EFF102 (a helper resets the kept global connection, so each forced call connects)
        _outer_connection(True)


def forced_holder_reset_per_item_tn(names: list[str]) -> None:
    for _ in names:
        # MUST NOT report EFF102: an attribute of an object a global holds is not the kept global
        _outer_holder_connection(True)


_shared_conn = None


def _shared_connection():
    import sqlite3

    global _shared_conn
    if _shared_conn is None:
        try:
            _shared_conn = sqlite3.connect(":memory:")
            _shared_conn.execute("PRAGMA journal_mode=WAL")
        except sqlite3.OperationalError:
            _shared_conn = None
            raise
    return _shared_conn


def _close_shared_connection() -> None:
    global _shared_conn
    _shared_conn = None


def _record_shared(name: str) -> None:
    _shared_connection().execute("CREATE TABLE IF NOT EXISTS t (x)")
    _shared_connection().execute("INSERT INTO t VALUES (?)", (name,))


def _record_after_close(name: str) -> None:
    _close_shared_connection()
    _shared_connection().execute("INSERT INTO t VALUES (?)", (name,))


def record_shared_per_item_tn(names: list[str]) -> None:
    for name in names:
        # MUST NOT report EFF102: the reset in the connection's own failure handler drops nothing kept
        _record_shared(name)


def record_after_close_per_item_tp(names: list[str]) -> None:
    for name in names:
        # EXPECT: EFF102 (each call closes the kept connection first, so each connects again)
        _record_after_close(name)


def _validate(name: str) -> None:
    if not name:
        raise ValueError(name)


class _ResetConnection:
    def __init__(self) -> None:
        self._conn = None

    def conn(self):
        import sqlite3

        if self._conn is None:
            self._conn = sqlite3.connect(":memory:")
        return self._conn

    def drop(self) -> None:
        self._conn = None

    def close(self, failed: bool) -> None:
        self._conn = None
        if failed:
            raise ValueError("closed after a failure")

    def check(self, name: str) -> None:
        try:
            _validate(name)
        except ValueError:
            self._conn = None
            raise

    def fresh(self):
        import sqlite3

        self._conn = None
        if self._conn is None:
            self._conn = sqlite3.connect(":memory:")
        return self._conn

    def reuse(self, force: bool = False):
        import sqlite3

        if force:
            self._conn = None
        if self._conn is None:
            self._conn = sqlite3.connect(":memory:")
        return self._conn


def dropped_per_item_tp(conn: _ResetConnection, names: list[str]) -> None:
    for name in names:
        conn.drop()
        # EXPECT: EFF102 (the helper resets the kept connection, so the next lookup connects again)
        conn.conn().execute(name)


def checked_per_item_tn(conn: _ResetConnection, names: list[str]) -> None:
    for name in names:
        conn.check(name)
        # MUST NOT report EFF102: the helper resets the connection only when it raises out of the loop
        conn.conn().execute(name)


def fresh_per_item_tp(conn: _ResetConnection, names: list[str]) -> None:
    for name in names:
        # EXPECT: EFF102 (the method sets the connection to None right before its test, so each call connects)
        conn.fresh().execute(name)


def reused_per_item_tn(conn: _ResetConnection, names: list[str]) -> None:
    for name in names:
        # MUST NOT report EFF102: the reset before the test runs only when the call forces it
        conn.reuse().execute(name)


def retried_per_item_tp(conn: _ResetConnection, names: list[str]) -> None:
    import sqlite3

    for name in names:
        try:
            # EXPECT: EFF102 (the handler drops the connection and the loop goes on, so the next lookup connects again)
            conn.conn().execute(name)
        except sqlite3.Error:
            conn.drop()


def stopped_per_item_tn(conn: _ResetConnection, names: list[str]) -> None:
    import sqlite3

    for name in names:
        try:
            # MUST NOT report EFF102: the handler drops the connection only right before it leaves the loop
            conn.conn().execute(name)
        except sqlite3.Error:
            conn.drop()
            break


def closed_per_item_tp(conn: _ResetConnection, names: list[str]) -> None:
    for name in names:
        conn.close(not name)
        # EXPECT: EFF102 (the helper raises only on a failure and otherwise returns with the connection reset)
        conn.conn().execute(name)


def cleared_or_run_tn(conn: _ResetConnection, names: list[str], clear_only: bool) -> None:
    for name in names:
        if clear_only:
            conn.drop()
        else:
            # MUST NOT report EFF102: the reset and the lookup are on the two arms of a test of a parameter
            conn.conn().execute(name)


def dropped_by_alias_tp(conn: _ResetConnection, names: list[str]) -> None:
    drop = conn.drop
    for name in names:
        drop()
        # EXPECT: EFF102 (the bound method resets the connection of the same object)
        conn.conn().execute(name)


def stopped_under_lock_tn(conn: _ResetConnection, names: list[str], lock: threading.Lock) -> None:
    for name in names:
        with lock:
            if not name:
                conn.drop()
                break
        # MUST NOT report EFF102: the reset is followed only by the break, which leaves the loop
        conn.conn().execute(name)


class _TableNames:
    def __init__(self, cur: sqlite3.Cursor) -> None:
        self.cur = cur
        self._names = None

    def forget(self) -> None:
        self._names = None

    def print_names_tp(self, keys: list[str]) -> None:
        for key in keys:
            self.forget()
            if self._names is None:
                # EXPECT: EFF103 (the helper clears the names the loop keeps, so the loop queries them again)
                self._names = self.cur.execute("SELECT name FROM sqlite_master").fetchall()
            print(key, self._names)


class _Columns:
    def __init__(self, cur: sqlite3.Cursor) -> None:
        self.cur = cur

    @cached_property
    def names(self):
        return self.cur.execute("SELECT name FROM sqlite_master").fetchall()

    def disable(self) -> None:
        self.names = None

    def print_rows_tn(self, rows: list[str]) -> None:
        for row in rows:
            if not row:
                self.disable()
            # MUST NOT report EFF103: the None stored in the cached property stays, so no read queries again
            print(row, self.names)


class _DatabaseRow:
    def __getitem__(self, path: str):
        import sqlite3

        return sqlite3.connect(path)


async def worker_per_row_tp(rows: list[_DatabaseRow]) -> None:
    import anyio

    for row in rows:
        # EXPECT: EFF102 (the worker takes the limiter and opens a connection per item)
        await anyio.to_thread.run_sync(itemgetter(":memory:"), row, limiter=None)


async def worker_one_row_tn(row: _DatabaseRow) -> None:
    import anyio

    # MUST NOT report EFF102: the worker opens one connection
    await anyio.to_thread.run_sync(itemgetter(":memory:"), row, limiter=None)


# ==============================================================================
# EFF112: a sort key with a definition for each platform
# ==============================================================================
if sys.platform == "win32":

    def rank(name: str):
        return len(name), name

    def stable_rank(name: str):
        return len(name), name

else:

    def rank(name: str):
        return name.lower()

    def stable_rank(name: str):
        return name.lower(), name


def show_names_tp(names: set[str]) -> None:
    # EXPECT: EFF112 (the second definition of rank ties "Foo" and "foo")
    print(sorted(names, key=rank))


def show_names_tn(names: set[str]) -> None:
    # MUST NOT report EFF112: both definitions of stable_rank include the name
    print(sorted(names, key=stable_rank))


def group_names(fn):
    return lambda name: name.lower()


@group_names
def grouped_rank(name: str):
    return name.lower(), name


@wraps(str.lower)
def wrapped_rank(name: str):
    return name.lower(), name


def show_grouped_tp(names: set[str]) -> None:
    # EXPECT: EFF112 (group_names replaces the key with one that ignores case)
    print(sorted(names, key=grouped_rank))


def show_wrapped_tn(names: set[str]) -> None:
    # MUST NOT report EFF112: wraps keeps the key that includes the name
    print(sorted(names, key=wrapped_rank))


# ==============================================================================
# EFF201: Effect boundary on writes
# Scopes: build_* | Forbidden writes: FreshNode.flag, FreshNode.entries["locked"]
# ==============================================================================
class FreshNode:
    def __init__(self) -> None:
        self.flag = False
        self.entries: dict[str, int] = {}

    def set_value(self, value: object) -> None:
        self.flag = value


_kept_nodes: list[FreshNode] = []


def build_fresh_node_tn() -> None:
    # MUST NOT report EFF201: the method writes the object the call made, which nothing kept yet
    FreshNode().set_value(True)


def build_kept_node_tp() -> None:
    node = FreshNode()
    _kept_nodes.append(node)
    # EXPECT: EFF201 (a list holds the object before the method writes it)
    node.set_value(True)


_callbacks: list[object] = []


def build_before_publishing_tn() -> None:
    node = FreshNode()
    callback = node.set_value
    # MUST NOT report EFF201: the method stays local until after the write
    node.set_value(True)
    _callbacks.append(callback)


def build_after_publishing_tp() -> None:
    node = FreshNode()
    _callbacks.append(node.set_value)
    # EXPECT: EFF201 (the callback holds the receiver when the write runs)
    node.set_value(True)


def _fill_entry(node, other) -> None:
    _kept_nodes.append(other)
    node.entries["locked"] = 1


def build_shared_entry_tp() -> None:
    node = FreshNode()
    # EXPECT: EFF201 (the helper publishes the same instance before filling its entry)
    _fill_entry(node, node)


def build_private_entry_tn() -> None:
    # MUST NOT report EFF201: only the other node is kept
    _fill_entry(FreshNode(), FreshNode())


def _publish_then_write(node: FreshNode, other: FreshNode) -> None:
    _kept_nodes.append(other)
    node.flag = True


def _write_then_publish(node: FreshNode, other: FreshNode) -> None:
    node.flag = True
    _kept_nodes.append(other)


def build_aliased_node_tp() -> None:
    node = FreshNode()
    # EXPECT: EFF201 (the same object passed twice is kept before the write)
    _publish_then_write(node, node)


def build_aliased_node_tn() -> None:
    node = FreshNode()
    # MUST NOT report EFF201: the other parameter is kept only after the write
    _write_then_publish(node, node)


def _store_entry(node, key: str) -> None:
    node.entries[key] = 1


def build_two_keys_tn(node: FreshNode) -> None:
    # MUST NOT report EFF201: neither key the calls pass is "locked"
    _store_entry(FreshNode(), "fresh")
    _store_entry(node, "other")


def build_locked_key_tp(node: FreshNode) -> None:
    _store_entry(FreshNode(), "fresh")
    # EXPECT: EFF201 (the key passed beside the parameter's object is "locked")
    _store_entry(node, "locked")


def build_locked_fresh_tn(node: FreshNode) -> None:
    # MUST NOT report EFF201: "locked" goes only with the object the call makes
    _store_entry(FreshNode(), "locked")
    _store_entry(node, "other")


def _store_typed_entry(node: FreshNode, key: str) -> None:
    node.entries[key] = 1


def build_locked_fresh_typed_tn(node: FreshNode) -> None:
    # MUST NOT report EFF201: "locked" goes only with the object the call makes
    _store_typed_entry(FreshNode(), "locked")
    _store_typed_entry(node, "other")


def build_locked_typed_tp(node: FreshNode) -> None:
    _store_typed_entry(FreshNode(), "other")
    # EXPECT: EFF201 (the key passed beside the parameter's object is "locked")
    _store_typed_entry(node, "locked")


class EntryCache:
    def __init__(self) -> None:
        self.entries: dict[str, int] = {}


def _store_either_entry(node: FreshNode | EntryCache, key: str) -> None:
    node.entries[key] = 1


def build_locked_cache_tn(cache: EntryCache) -> None:
    # MUST NOT report EFF201: "locked" goes only with an object of the other class of the union
    _store_either_entry(cache, "locked")


def build_locked_union_tp(node: FreshNode) -> None:
    # EXPECT: EFF201 (the object passed beside "locked" is a FreshNode)
    _store_either_entry(node, "locked")


# ==============================================================================
# EFF201: A decorator binds the call's arguments only where it hands them on
# Scopes: decorated_* | Forbidden writes: FreshNode.flag
# ==============================================================================
class PlainNode:
    flag = False


def _logged(fn):
    @wraps(fn)
    def wrapper(*args, **kwargs):
        return fn(*args, **kwargs)

    return wrapper


def _with_plain_node(fn):
    @wraps(fn)
    def wrapper(*args, **kwargs):
        return fn(PlainNode(), *args, **kwargs)

    return wrapper


@_logged
def _flag_logged(node) -> None:
    node.flag = True


@_with_plain_node
def _flag_injected(node, other) -> None:
    node.flag = True


def decorated_logged_tp(node: FreshNode) -> None:
    # EXPECT: EFF201 (the wrapper hands the node on to the function it decorates)
    _flag_logged(node)


def decorated_injected_tn(node: FreshNode) -> None:
    # MUST NOT report EFF201: the wrapper hands the function a node of its own first
    _flag_injected(node)


@transaction.atomic
def _flag_atomic(node) -> None:
    node.flag = True


@audited
def _flag_audited(node) -> None:
    node.flag = True


def decorated_atomic_tp(node: FreshNode) -> None:
    # EXPECT: EFF201 (the transaction runs the function with the call's arguments)
    _flag_atomic(node)


def decorated_audited_tn(node: FreshNode) -> None:
    # MUST NOT report EFF201: a library decorator heki does not know may hand other arguments
    _flag_audited(node)


class _Traced(ContextDecorator):
    def __enter__(self) -> _Traced:
        return self

    def __exit__(self, *exc: object) -> bool:
        return False


class _TracedFresh(_Traced):
    def __call__(self, fn):
        def wrapper(*args, **kwargs):
            return fn(FreshNode(), *args[1:], **kwargs)

        return wrapper


@_Traced()
def _flag_traced(node) -> None:
    node.flag = True


@_TracedFresh()
def _flag_traced_fresh(node) -> None:
    node.flag = True


def decorated_traced_tp(node: FreshNode) -> None:
    # EXPECT: EFF201 (the context decorator runs the function with the call's arguments)
    _flag_traced(node)


def decorated_traced_fresh_tn(node: FreshNode) -> None:
    # MUST NOT report EFF201: the subclass's own __call__ may hand the function other arguments
    _flag_traced_fresh(node)


# ==============================================================================
# EFF201: A blocking subscript waits on the thread running the getter
# ==============================================================================
class Lookup:
    def __getitem__(self, name: str) -> int:
        time.sleep(0.1)
        return 1


def lookup_here_tp(rows: list[Lookup]) -> list[int]:
    # EXPECT: EFF201 (each lookup waits on the calling thread)
    return list(map(itemgetter("key"), rows))


def lookup_elsewhere_tn(rows: list[Lookup], pool: ThreadPoolExecutor) -> list[int]:
    # MUST NOT report EFF201: each lookup waits on a worker
    return list(pool.map(itemgetter("key"), rows))


# ==============================================================================
# EFF201: A read through an untyped helper parameter, tied by the class passed
# Scopes: read_* | Forbidden reads: ReadModel.results (unresolved not reported)
# ==============================================================================
class ReadModel:
    results: list[int] = []


class OtherModel:
    results: list[int] = []


def _results_of(model):
    return model.results


def read_model_tp(model: ReadModel) -> list[int]:
    # EXPECT: EFF201 (the helper reads the results of the model passed)
    return _results_of(model)


def read_other_tn(model: OtherModel) -> list[int]:
    # MUST NOT report EFF201: the helper reads the results of another class
    return _results_of(model)


# ==============================================================================
# EFF102: a cached property behind a dotted getter
# ==============================================================================
class ClientHolder:
    @cached_property
    def client(self):
        import sqlite3

        return sqlite3.connect(":memory:")


class StoredClient:
    holder: ClientHolder


class NewClient:
    @property
    def holder(self) -> ClientHolder:
        return ClientHolder()


def stored_clients_tn(rows: list[StoredClient]):
    # MUST NOT report EFF102: the holder on each item already exists
    return list(map(attrgetter("holder.client"), rows))


def new_clients_tp(rows: list[NewClient]):
    # EXPECT: EFF102 (each read of holder creates another object)
    return list(map(attrgetter("holder.client"), rows))
