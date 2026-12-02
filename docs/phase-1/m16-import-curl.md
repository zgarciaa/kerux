# Phase 1, milestone 16 — Import cURL

[Phase 1](README.md) · Proposed · Labels: `area:import` `good first issue`

## Goal

A `curl` command line becomes a `Request`. Done when fixture tests pass for:

- `-X`, `-H`, `-d` / `--data` / `--data-raw` / `--data-binary`,
  `--data-urlencode`, `-F`, `-u`, `-b`, `--url`, `-G`, `-k`, `-L`,
  `--compressed`.
- Commands copied with "Copy as cURL" from Chrome and Firefox, in their
  bash and `cmd` forms ([Q25](../open-questions.md#q25)).
- Unknown flags produce warnings in the result, not a failure.

## Design

- First check whether `curl-parser` is maintained and covers the list
  ([Q15](../open-questions.md#q15)); otherwise a small parser on top of
  `shell-words`.

## Results

_Pending._
