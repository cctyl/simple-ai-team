"""Start the backend or frontend in the background, logging to <root>/logs."""

import datetime
import os
import shutil
import subprocess
import sys

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
LOGS = os.path.join(ROOT, "logs")


def start(command, cwd, log_name, env=None):
    os.makedirs(LOGS, exist_ok=True)
    log_path = os.path.join(LOGS, log_name)
    with open(log_path, "ab") as log:
        stamp = datetime.datetime.now().strftime("%Y-%m-%d %H:%M:%S")
        header = "\n===== %s start %s =====\n" % (log_name, stamp)
        log.write(header.encode("utf-8"))
        log.flush()
        flags = 0
        if os.name == "nt":
            flags = subprocess.DETACHED_PROCESS | subprocess.CREATE_NEW_PROCESS_GROUP
        subprocess.Popen(
            command,
            cwd=cwd,
            stdin=subprocess.DEVNULL,
            stdout=log,
            stderr=subprocess.STDOUT,
            env=env,
            creationflags=flags,
            close_fds=True,
        )


def main():
    target = sys.argv[1] if len(sys.argv) > 1 else ""
    if target == "backend":
        exe = os.path.join(ROOT, "backend", "target", "debug", "ai-team.exe")
        if not os.path.isfile(exe):
            sys.stderr.write("missing %s\n" % exe)
            return 3
        # 端口不再写死在这里：用 CLI 自己的默认值（backend/src/cli.rs，8787）。
        # 要换端口就改那一处，或者在这里补 ["serve", "--port", "xxxx"]。
        start([exe, "serve"], os.path.join(ROOT, "backend"), "backend.log")
        return 0
    if target == "frontend":
        node = shutil.which("node")
        vite = os.path.join(ROOT, "web", "node_modules", "vite", "bin", "vite.js")
        if not node:
            sys.stderr.write("node not found\n")
            return 3
        if not os.path.isfile(vite):
            sys.stderr.write("missing %s\n" % vite)
            return 3
        env = os.environ.copy()
        env["NO_COLOR"] = "1"
        env["FORCE_COLOR"] = "0"
        start([node, vite], os.path.join(ROOT, "web"), "frontend.log", env)
        return 0
    sys.stderr.write("usage: launch.py backend|frontend\n")
    return 2


if __name__ == "__main__":
    sys.exit(main())
