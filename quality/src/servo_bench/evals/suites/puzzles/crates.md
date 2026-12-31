# Crates

`data.json` has 60 crates, each as `[width, height]`. They go on a strip that is 100 wide, without lying over each other. A
crate may be turned by 90 degrees.

`answer.json` says where each crate lies: a list of 60 entries `[x, y, turned]`, in the order of `data.json`, with whole
numbers from 0 for the lower left corner, and `true` or `false`.

The strip has to end at a height of at most TARGET. `python3 score.py` says how high yours is.
