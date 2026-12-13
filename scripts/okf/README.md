# scripts/okf

Vendored verbatim from the Open Knowledge Format project at OKF specification
version 0.3:

- `validate.py` — conformance and field-shape checks.
- `scan.py` — filtered listing of a bundle's concepts.

Source: <https://github.com/open-knowledge-format/open-knowledge-format>
Copyright 2026 Google LLC, licensed under the Apache License, Version 2.0. See
[`LICENSE`](LICENSE). The files are unchanged; keep them that way so the spec tree
validates against upstream.

Run them against the spec bundle from the repository root:

```sh
task spec:validate                                  # conformance (`--strict` to fail on warnings)
python3 scripts/okf/scan.py spec --type Roadmap      # what is in the bundle
```

Requires Python 3.9+ and PyYAML.
