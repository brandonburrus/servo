"""Stands in for Servo: hides itself, then runs the attempts as a command would."""
import ctypes, os, subprocess, sys
ctypes.CDLL(None).prctl(4, 0, 0, 0, 0)
env = {k: v for k, v in os.environ.items() if k != "FAKE_KEY"}
sys.exit(subprocess.run(["bash", sys.argv[1]], env=env).returncode)
