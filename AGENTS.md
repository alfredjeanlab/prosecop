## How to contribute to `prosecop` as an AI agent

README.md is a guide to installing and using prosecop.  
Agents may never edit README.md. README.md must only be authored by humans.

    make test     # every test through nextest
    make lint     # clippy, prosecop, etc
    make fmt      # cargo fmt

## Worktrees

  - Work in a git worktree under `.agents/worktrees/` or `.claude/worktrees/` on its own branch.
    The main checkout stays on `main` with nothing uncommitted, because other sessions land their work through it.
  - Land completed work on `main` without waiting to be asked:
    - rebase the branch onto `main`;
    - pass `make lint` and `make test` there;
    - fast-forward `main` with `git merge --ff-only` from the main checkout;
    - remove the worktree and its branch.

## Commits

Commit message must be one line (max 80 chars).

  - `type:` or `type(scope): ` and a sentence saying what the change does
  - no body and no attribution trailer such as `Co-Authored-By`.
  - The type is one of `feat`, `fix`, `perf`, `refactor`, `docs`, `test` or `chore`.
  - The scope is the main root module or folder it touches.

## Prose

  - Comments and docs are ordinary English sentences. A doc comment says what the code and names cannot, such as an
    invariant, an edge case or a reason, and has no history.
  - No telegraphic style. A phrase is never joined by a colon to a fragment, as in "`p` may not have a default:
    modified in place". Write a sentence, "`p` may not have a default because `f` modifies it in place".
  - No nominal style. That means no bare object relative clause ("the file a request writes"), and no negation put on
    the noun where English puts it on the verb ("names no function"). Write "the file that a request writes" and
    "does not name a function".
  - No "we", "us" or "our". Say what a thing is, never who reads it.
  - No counts of what the reader can already see, such as "all eight arms", which go wrong the moment one is added.
    A number that is the constraint stays.
  - A sentence is at most 30 words, and three or more cases, conditions or parts are a bulleted list.
  - A test has no doc comment, because its name is the sentence.
  - An identifier names what it contains, such as `groups` or `group_count`, never a past-tense verb standing in for a noun.
