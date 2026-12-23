# Reads the threads of running Python programs from outside, without stopping them: Python 3.14
# and later can, for programs of the same version. Arguments: process ids.
import sys


def text(s):
    s = str(s)
    # Python 3.14.0 reads a name that is not ASCII from the wrong place: the start of it is there.
    if "\0" in s:
        s = s.replace("\0", "") + "..."
    return " ".join(s.split())


def frames(stack):
    for f in stack:
        line = getattr(f, "lineno", None)
        if line is None:  # later versions give a whole range
            line = getattr(getattr(f, "location", None), "lineno", None) or 0
        print("frame\t%s\t%d\t%s" % (text(f.filename), line, text(f.funcname)))


def threads(found):
    for t in found:
        # Later versions list interpreters, each with its threads.
        yield from t.threads if hasattr(t, "threads") else (t,)


def read(debugging, pid):
    """The reader and the threads; the last error when none of the tries worked."""
    for left in reversed(range(50)):
        try:
            reader = debugging.RemoteUnwinder(pid, all_threads=True)
            return reader, list(threads(reader.get_stack_trace()))
        except PermissionError:
            raise
        except Exception:
            # The program goes on meanwhile: a read that met a change is done again.
            if not left:
                raise


def look(debugging, pid):
    try:
        reader, found = read(debugging, pid)
    except Exception as e:
        print("failed\t%d\t%s" % (pid, text(e) or type(e).__name__))
        return
    print("process\t%d" % pid)
    for t in found:
        print("thread\t%d\t" % t.thread_id)
        frames(t.frame_info)
    try:
        for owner in reader.get_all_awaited_by():
            for t in owner.awaited_by:
                print("task\t%d\t%s" % (t.task_id, text(t.task_name)))
                for c in t.coroutine_stack:
                    frames(c.call_stack)
    except Exception:
        pass  # a program without asyncio


if __name__ == "__main__":
    sys.stdout.reconfigure(encoding="utf-8", errors="backslashreplace")
    try:
        import _remote_debugging
    except ImportError:
        print("version\t%d.%d" % sys.version_info[:2])
    else:
        for pid in sys.argv[1:]:
            look(_remote_debugging, int(pid))
    print("end")
