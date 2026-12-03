# Repository settings

The GitHub settings of `zgarciaa/kerux`, written down so they can be checked
and reapplied. Decided by the owner on 2026-12-03, when the repo was prepared
to go public ([Q19](open-questions.md#q19)). Commands use `gh`;
`R=zgarciaa/kerux`.

## Branches and merges

- `main` is the only long-lived branch; no `development` branch. Releases
  are tags on `main` (`v0.1.0`, cargo-dist; Q18).
- Two rulesets on the default branch, kept in
  [`.github/rulesets/`](../.github/rulesets/):
  - **`main-protect`**: no deletion, no force push, linear history. No
    bypass, not even for the owner.
  - **`main-pull-requests`**: changes go through a pull request whose
    required checks pass: `check (windows-latest)`, `check (ubuntu-latest)`
    and `deny` from `CI`. No approving review is required (one maintainer
    cannot approve their own PRs); review threads must be resolved; the only
    merge method is rebase. The repository admin role (the owner) can bypass
    it, to push straight to `main` when a PR adds nothing (a `docs:` results
    commit, a fix to a broken `main`).
- `CI macOS` is not a required check: hosted macOS runners go unassigned for
  lack of capacity. It runs on every push to `main` and by hand.
- Merge methods: rebase only (no merge commits, no squash), so every
  Conventional Commit of a branch lands on `main` as it is. Head branches
  are deleted after merge.

Rulesets and private vulnerability reporting need the repo public on the
Free plan; apply them right after the visibility change.

## Apply

```sh
R=zgarciaa/kerux

# Repo (any visibility)
gh repo edit $R \
  --description "Open-source desktop HTTP client in Rust: native GPU UI, collections as plain files in Git, and a CLI that runs them in CI." \
  --enable-issues --enable-wiki=false --enable-projects=false --enable-discussions=false \
  --enable-merge-commit=false --enable-squash-merge=false --enable-rebase-merge \
  --delete-branch-on-merge \
  --add-topic http-client,api-client,rest-client,rust,gpui,desktop-app,cli
gh api -X PUT repos/$R/actions/permissions/workflow \
  -f default_workflow_permissions=read -F can_approve_pull_request_reviews=false

# After the repo is public
gh api -X POST repos/$R/rulesets --input .github/rulesets/main-protect.json
gh api -X POST repos/$R/rulesets --input .github/rulesets/main-pull-requests.json
gh api -X PUT repos/$R/private-vulnerability-reporting
gh api -X PUT repos/$R/vulnerability-alerts
```

Dependabot alerts are on; Dependabot security *updates* (automatic PRs for
Cargo dependencies) stay off, because dependency changes are discussed first
(CONTRIBUTING.md). `.github/dependabot.yml` updates GitHub Actions only.
Workflows from first-time contributors' forks need approval to run (GitHub's
default for public repos).

## Check

```sh
gh api repos/$R/rulesets --jq '.[].name'
gh api repos/$R --jq '{visibility, allow_merge_commit, allow_squash_merge, allow_rebase_merge, delete_branch_on_merge}'
```

## History

The repo was created private on 2026-12-02. Before it went public its
history was rewritten so that commits carry the GitHub noreply address
instead of a personal one, and the repo was recreated so that no copy of
the old commits stayed on GitHub. The Actions runs cited by the Phase 0
milestone files (run ids 46913929910, 46934123703, 47158754932,
47158783542) belonged to the first repo and are gone; their results stay
written in those files.

It was recreated a second time the same day, about an hour after going
public, to take notes about the owner's local setup out of the history.
Pull request #1 and the runs of that second repo (47190197309,
47190197444) went with it.
