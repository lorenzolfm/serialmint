{ pkgs }:
pkgs.writeText "test-postgres-cleanup.py" ''
  import fcntl
  import os
  from pathlib import Path
  import shutil
  import stat
  import subprocess
  import sys
  import time

  action, location, argument = sys.argv[1:]
  directory = Path(location)
  exclusive = fcntl.LOCK_EX | fcntl.LOCK_NB

  def launch(mode, value, descriptors=()):
      return subprocess.Popen(
          [sys.executable, "-I", __file__, mode, location, str(value)],
          stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL,
          cwd="/", start_new_session=True, pass_fds=descriptors,
      )

  def ensure(seconds):
      (directory / "worktree").write_bytes(os.environb[b"PWD"])
      (directory / "idle").write_text(str(seconds))
      if seconds:
          with (directory / "reaper").open("a+") as lock:
              try:
                  fcntl.flock(lock, exclusive)
              except BlockingIOError:
                  pass
              else:
                  worker = launch("reap", lock.fileno(), (lock.fileno(),))
                  (directory / "reaper.pid").write_text(str(worker.pid))
      launch("sweep", 0)

  def small_file(path):
      info = path.lstat()
      return stat.S_ISREG(info.st_mode) and info.st_size <= 8192

  def stop(path):
      data = path / "data"
      pid = data / "postmaster.pid"
      if data.is_symlink():
          return
      if pid.exists():
          if not small_file(pid):
              return
          fields = pid.read_text().splitlines()
          if not data.samefile(fields[1]):
              return
          socket_lock = path / ".s.PGSQL.5432.lock"
          if not small_file(socket_lock) or socket_lock.read_text().splitlines()[:3] != fields[:3]:
              return
          if subprocess.run(
              ["pg_isready", "-h", path, "-p", "5432", "-U", "postgres", "-d", "postgres"],
              timeout=5,
          ).returncode != 0:
              return
          subprocess.run(
              ["pg_ctl", "stop", "-D", data, "-m", "fast", "-w", "-t", "4"],
              check=True, timeout=5,
          )
      shutil.rmtree(path)

  def sibling_due(path, expired):
      worktree = path / "worktree"
      if not small_file(worktree):
          return False
      checkout = worktree.read_bytes()
      if not checkout.startswith(b"/") or b"\x00" in checkout:
          return False
      if not expired:
          try:
              os.stat(checkout)
              return False
          except FileNotFoundError:
              pass
      checksum = subprocess.check_output(["cksum"], input=checkout, timeout=1)
      return checksum.split()[0].decode() == path.name.rsplit("-", 1)[1]

  def inspect_cluster(path, watcher=None):
      info = path.lstat()
      if info.st_uid != os.getuid() or info.st_mode != stat.S_IFDIR | 0o700:
          return
      if not small_file(path / "lock"):
          return
      with (path / "lock").open("rb") as lock:
          fcntl.flock(lock, exclusive)
          if not os.path.samestat(info, path.lstat()):
              return
          if watcher is not None:
              if not os.path.samestat(os.fstat(watcher), (path / "reaper").stat()):
                  return
          runs = os.open(path, os.O_RDONLY | os.O_DIRECTORY)
          try:
              fcntl.flock(runs, exclusive)
              idle = path / "idle"
              if not small_file(idle):
                  return
              seconds = int(idle.read_text())
              if not 0 <= seconds <= 999999999:
                  return
              remaining = idle.stat().st_mtime + seconds - time.time()
              if watcher is None:
                  if not sibling_due(path, seconds > 0 and remaining <= 0):
                      return
              elif seconds == 0:
                  fcntl.flock(watcher, fcntl.LOCK_UN)
                  return
              elif remaining > 0:
                  return min(remaining, 5)
              stop(path)
          finally:
              os.close(runs)

  def reap(watcher):
      while True:
          try:
              delay = inspect_cluster(directory, watcher)
          except BlockingIOError:
              delay = 1
          if delay is None:
              return
          assert 0 < delay <= 5
          time.sleep(delay)

  def sweep():
      deadline = time.monotonic() + 10
      prefix = directory.name.rsplit("-", 1)[0] + "-"
      for entry in os.scandir(directory.parent):
          if time.monotonic() >= deadline:
              break
          if not entry.name.startswith(prefix) or not entry.name[len(prefix):].isdecimal():
              continue
          sibling = Path(entry.path)
          if sibling == directory:
              continue
          try:
              inspect_cluster(sibling)
          except (OSError, ValueError, IndexError, subprocess.SubprocessError):
              pass

  if action == "ensure":
      ensure(int(argument))
  elif action == "reap":
      reap(int(argument))
  elif action == "sweep":
      sweep()
  else:
      raise ValueError(action)
''
