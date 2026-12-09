"""Entry point for ``python -m servo_bench``.

Scaffold only: the Harbor adapter lands with the M0 evals task. Until then this
exits non-zero so a caller cannot mistake a no-op for a passing run.
"""

import sys


def main() -> int:
    print("servo-bench: not implemented yet (see spec/tech-spec.md, milestone M0)", file=sys.stderr)
    return 2


if __name__ == "__main__":
    raise SystemExit(main())
