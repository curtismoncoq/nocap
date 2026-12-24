# GitHub Issues

Track issues and specs in `curtismoncoq/nocap`. Run `gh` from the clone.

- Publish a spec or ticket with `gh issue create --title "..." --body-file ...`.
- Fetch a ticket with `gh issue view <number> --comments`. Include labels when reading structured data.
- List work with `gh issue list --state open --json number,title,body,labels,comments`. Filter by label or state as needed.
- Use `gh issue comment`, `gh issue edit --add-label` or `--remove-label`, and `gh issue close --comment` for updates. Follow `triage-labels.md`.

**PRs as a request surface: no.**

## Wayfinding

Use one issue labelled `wayfinder:map` for notes, decisions and open questions.
Link child tickets as GitHub sub-issues via `gh api`. Label each child with
`wayfinder:research`, `wayfinder:prototype`, `wayfinder:grilling` or
`wayfinder:task`. If sub-issues are unavailable, maintain a task list on the
map and put `Part of #<map>` at the top of each child.

Use native GitHub issue dependencies for blockers. When adding a blocker via
`gh api`, supply its numeric database ID in the issue_id field. If dependencies
are unavailable, list blocking issue numbers on a `Blocked by` line in the child.

Choose the first open, unassigned child in map order with no open blockers.
Claim it with `gh issue edit <number> --add-assignee @me`. On resolution,
comment with the answer, close the ticket and link the decision from the map.
