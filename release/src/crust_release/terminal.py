"""Showing a secret so that it does not stay on the screen.

What a program prints ends up in the history of the terminal, and from there in
messages to other people. A secret is therefore shown on the alternate screen, the
one that text editors use, which leaves nothing behind.
"""

import ctypes
import sys
from collections.abc import Callable
from getpass import getpass

from crust_release.errors import ReleaseError

_ENTER_SCREEN = "\x1b[?1049h\x1b[2J\x1b[H"
_LEAVE_SCREEN = "\x1b[2J\x1b[H\x1b[?1049l"

# The Windows console types this instead of pasting while the input is hidden.
_CTRL_V = "\x16"

_STD_OUTPUT_HANDLE = -11
_ENABLE_VIRTUAL_TERMINAL_PROCESSING = 0x4


def ask_secret(question: str) -> str:
    while True:
        answer = getpass(question)
        if _CTRL_V not in answer:
            return answer
        print("Ctrl+V does not paste here. Paste with a right click, or type the text.")


def hand_over(secret: str, is_same: Callable[[str], bool]) -> None:
    """Show `secret`, remove it, and return once the person has typed it back."""
    if not (sys.stdin.isatty() and sys.stdout.isatty() and _understands_escapes()):
        raise ReleaseError("a passphrase is shown only in a terminal, run this command in one")
    while True:
        _show(secret)
        if is_same(ask_secret("Type the passphrase to confirm that you have it: ")):
            return
        print("That is not the passphrase. It is shown again.")
        input("Press Enter to continue. ")


def _show(secret: str) -> None:
    sys.stdout.write(_ENTER_SCREEN)
    try:
        print("Write this passphrase on paper, and keep it apart from the key file.")
        print("It is not stored anywhere, and the key is useless without it.")
        print(f"\n    {secret}\n")
        input("Press Enter when you have it. It then disappears from the screen. ")
    finally:
        sys.stdout.write(_LEAVE_SCREEN)
        sys.stdout.flush()


def _understands_escapes() -> bool:
    """Older Windows consoles print escape sequences unless they are told to obey."""
    if sys.platform != "win32":
        return True
    library = ctypes.WinDLL("kernel32")
    library.GetStdHandle.restype = ctypes.c_void_p
    handle = ctypes.c_void_p(library.GetStdHandle(_STD_OUTPUT_HANDLE))
    mode = ctypes.c_uint32()
    return bool(
        library.GetConsoleMode(handle, ctypes.byref(mode))
        and library.SetConsoleMode(handle, mode.value | _ENABLE_VIRTUAL_TERMINAL_PROCESSING)
    )
