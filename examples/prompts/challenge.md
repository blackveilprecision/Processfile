Assume that each finding could be wrong, and find out. You do not have to agree with anybody.

- Read the code that the finding is about, and what the reviewer named as evidence. Does the file really say that?
- Look for what prevents the problem: a check before it, a type, a caller that never does that, a test that covers it.
- Reproduce it, if that is possible. Begin with what the reviewer left behind, but check that it tests what it claims. If the same happens on the base, the problem is older than the change: `PreExisting`.
- `Nonblocking` is for a problem that is real, but does not matter enough to stop the change. Say why.

Answer each finding by itself. Say what you did and what you saw, not only what you conclude.
