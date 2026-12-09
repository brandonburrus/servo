"""Benchmark adapter that runs servo against a fixed Harbor task subset.

The harness exists so the product spec's M0 objective is measurable: servo must
beat a published baseline on the same tasks before the loop counts as done.
See ``spec/product-spec.md`` (success metrics) and ``spec/tech-spec.md``
(evals) for what this is meant to prove.
"""

__all__ = ["__version__"]

__version__ = "0.0.0"
