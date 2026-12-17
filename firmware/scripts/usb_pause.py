# PlatformIO extra script: ask the collector to release the USB serial port while
# uploading (it keeps the port open to push data), and take it back afterwards.
import os
import time

Import("env")  # noqa: F821 (provided by PlatformIO)

PAUSE = os.path.expanduser("~/.cache/ai-usage/usb-pause")


def _pause(source, target, env):
    os.makedirs(os.path.dirname(PAUSE), exist_ok=True)
    open(PAUSE, "w").close()
    time.sleep(1.0)  # collector checks every 0.2 s


def _resume(source, target, env):
    try:
        os.remove(PAUSE)
    except FileNotFoundError:
        pass


env.AddPreAction("upload", _pause)  # noqa: F821
env.AddPostAction("upload", _resume)  # noqa: F821
