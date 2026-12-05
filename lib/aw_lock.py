#!/usr/bin/env python3
"""Portable file locking helper backed by kernel fcntl.flock."""

import errno
import fcntl
import os
from pathlib import Path
import stat
import subprocess
import sys


def main(argv: list[str] | None = None) -> int:
    args = list(sys.argv[1:] if argv is None else argv)
    nonblock = False
    while args and args[0] in ("-n", "--nonblock"):
        nonblock = True
        args.pop(0)
    if not args:
        print(
            "usage: aw_lock.py [--nonblock] <lockfile> [--] <command> [args...]",
            file=sys.stderr,
        )
        return 2
    lock_path = Path(args.pop(0))
    if args and args[0] == "--":
        args.pop(0)
    if not args:
        print(
            "usage: aw_lock.py [--nonblock] <lockfile> [--] <command> [args...]",
            file=sys.stderr,
        )
        return 2

    lock_path.parent.mkdir(parents=True, exist_ok=True)
    # Keep a stable inode; unlinking a lock file would allow concurrent owners.
    open_flags = os.O_CREAT | os.O_RDWR | getattr(os, "O_NOFOLLOW", 0) | getattr(os, "O_CLOEXEC", 0)
    try:
        fd = os.open(lock_path, open_flags, 0o600)
    except OSError as exc:
        print(f"aw_lock: cannot open lock file {lock_path}: {exc}", file=sys.stderr)
        return 2
    try:
        st = os.fstat(fd)
        if not stat.S_ISREG(st.st_mode):
            print(f"aw_lock: refusing non-regular lock file: {lock_path}", file=sys.stderr)
            return 2
        with os.fdopen(fd, "r+", encoding="utf-8") as lock_stream:
            fd = -1
            flags = fcntl.LOCK_EX | (fcntl.LOCK_NB if nonblock else 0)
            try:
                fcntl.flock(lock_stream.fileno(), flags)
            except BlockingIOError:
                return 1
            except OSError as exc:
                if nonblock and exc.errno in (errno.EACCES, errno.EAGAIN):
                    return 1
                raise
            completed = subprocess.run(args, close_fds=True, check=False)
            return completed.returncode
    finally:
        if fd >= 0:
            os.close(fd)


if __name__ == "__main__":
    sys.exit(main())
