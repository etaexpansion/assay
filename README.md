# Assay

A rigorous test suite for establishing the correctness of alternative Rust
compilers.

## Motivation

Suppose you wish to write an alternative Rust compiler, like the
[GCC RS](https://github.com/Rust-GCC/gccrs) folks or the
[mrustc](https://github.com/thepowersgang/mrustc?utm_source=chatgpt.com) folks
have. How do you know whether your compiler is *correct* - that is, whether you
produce semantically equivalent programs to the offical `cargo`?

There are a few possible approaches:

- Oracle tests: Compare your Rust compiler with the official one to see if
  the outputs on a set of known programs are identical.
- Fuzz tests: Generate a random Rust program, feed it into your new compiler,
  and check that it produces equivalent results to `rustc`

Note, importantly, that you probably do *not* want to check that the programs
you emit are literally bit-identical[^1] to the official compiler's, since you
may wish to generate completely different instructions. Indeed, you probably
don't care whether your *error messages* are identical as well! Maybe you want
to try forking the compiler to make the error messages easier to grok[^2].
But:

- You probably want code that fails to compile on `rustc` to not compile on
  your compiler
- You probably want programs to behave *semantically* identically: Same
  inputs, same outputs. Especially, *tests should pass.*

If you're looking for an out of the box test suite which checks these
constraints, `assay` is for you.

[^1]: Yes, I know `bit-identical` is one of Claude's favorite words. Yes, I
(a human being!) am using it, because I think it's the right phrase.
[^2]: I would be very surprised if this is your motivation, because I think
Rust's error messages are excellent, and you should probably just submit a
PR to the original compiler.

