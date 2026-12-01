The Words tarball is a patched build of the `words` package from [pierrecomputer/pierre](https://github.com/pierrecomputer/pierre). Its `devbench-fork.json` records the source commit and the upstream base. The patches add opt-in options, all off by default so default output stays byte-identical to upstream:

- `singleTilde: false`: only `~~` strikes.
- `windowsPaths`: backslashes in Windows drive paths stay.
- `codeMeta`: code fence info after the language becomes `data-meta`.
- `sourcePositions`: `data-sourcepos` byte ranges on list items, links, images, code blocks, math and directives.
- `directives`: the named remark-directive text and leaf directives.
- `escapeHtml`: raw HTML renders as escaped text.
- `leadingWhitespace`: spaces typed at the start of paragraph lines show, in `data-leading-whitespace` spans.
- `texDelimiters`: with `math`, `\(…\)` and `\[…\]` are math, as DevBench's llm-math reads them.
- `autolinkBoundaries`: end ASCII bare URLs before CJK/Arabic punctuation and keep trailing `_`/`~` when not closing emphasis.

To replace it, apply the change on a branch of pierre based on the commit in `devbench-fork.json`, bump `packages/words/package.json` to the next prerelease version and update `devbench-fork.json`'s `source`, then run `moon run words:build` (or `node scripts/build.ts && tsdown`) and `npm pack` in `packages/words`. Name the archive with the first eight characters of the source commit, like the current `pierre-words-…-7c04b7f1.tgz`, update the path in `apps/web/package.json`, and run `vp i`.

Change it through a rebuilt tarball, never with a pnpm patch: the next tarball would drop the patch without a trace.
