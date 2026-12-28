"""Hands an agent its tickets as a user does: the next one when it has ended its turn.

The agent is one process that reads its messages from the standard input, a line of JSON each
(`--input-format stream-json` of Claude Code). So it has everything it was told and did before, and
its Stop hooks run at the end of every turn. The harness holds the other end outside the sandbox,
where the agent cannot see it.
"""

from __future__ import annotations

import json
import subprocess
import threading
import uuid
from collections.abc import Callable, Iterator, Sequence
from contextlib import contextmanager, suppress
from typing import IO, Any

# What still comes out of a command that has ended is there at once.
REST_SECONDS = 60


class Conversation:
    """The messages of a user. `after_turn` is called between a turn and the next message, when the
    agent does nothing."""

    def __init__(self, messages: Sequence[str], after_turn: Callable[[], None]) -> None:
        self._messages = messages
        self._after_turn = after_turn
        self._error: Exception | None = None

    @contextmanager
    def held(self, process: subprocess.Popen[bytes], log: IO[bytes]) -> Iterator[None]:
        """Talk to `process`, which has to end within the block, and keep what it says in `log`."""
        talk = threading.Thread(target=self._hold, args=(process, log), daemon=True)
        talk.start()
        try:
            yield
        finally:
            talk.join(REST_SECONDS)
        if self._error:
            raise self._error

    def _hold(self, process: subprocess.Popen[bytes], log: IO[bytes]) -> None:
        assert process.stdin and process.stdout
        try:
            for message in self._messages:
                name = str(uuid.uuid4())
                _send(process.stdin, message, name)
                if not _reads_to_the_end_of(name, process.stdout, log):
                    break
                self._after_turn()
        except BrokenPipeError:
            # The agent is gone. How it ended tells its status.
            pass
        except Exception as error:
            self._error = error
        finally:
            _close(process.stdin)
            for line in process.stdout:
                log.write(line)


def _send(stdin: IO[bytes], message: str, name: str) -> None:
    said = {"role": "user", "content": message}
    line = {"type": "user", "uuid": name, "parent_tool_use_id": None, "message": said}
    stdin.write(json.dumps(line).encode() + b"\n")
    stdin.flush()


def _reads_to_the_end_of(name: str, stdout: IO[bytes], log: IO[bytes]) -> bool:
    """Keep what the agent says until it has answered the message. There is no answer when it ends
    or fails. A turn may also end that answers no message, after work in the background."""
    for line in stdout:
        log.write(line)
        log.flush()
        event = _event(line)
        if event.get("type") == "result":
            if event.get("is_error"):
                return False
            if name in event.get("user_message_uuids", [name]):
                return True
    return False


def _event(line: bytes) -> dict[str, Any]:
    try:
        event = json.loads(line)
    except ValueError:
        return {}
    return event if isinstance(event, dict) else {}


def _close(stdin: IO[bytes]) -> None:
    with suppress(BrokenPipeError):
        stdin.close()
