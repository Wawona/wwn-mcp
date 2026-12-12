# Shared engineering procedure

Laws live in `~/.cursor/rules/engineering-verification.mdc`. Do not copy them into skills.

## Director steps

1. Restate the objective as a falsifiable predicate.
2. Name three assumptions that would void the result if false.
3. Attack the premise. Stop if the requested layer does not own the capability.
4. Find the existing implementation and its consumers.
5. Build a task graph. A blocked node does not block an independent node.
6. Apply shared-infrastructure-first (rule `shared-infrastructure-first`).
7. Load only the skills whose tags match the failing capability.
8. Write the acceptance check before changing code.
9. Reproduce the failure, or record why the artifact is gone.
10. Change the owning layer. Leave consumer patches out until the shared check passes.
11. Run a positive case, a negative case, and the regression that failed before.
12. Hostile review is a different model or a person. Self-review is labeled self-review.
13. On a failed check, change the hypothesis. Do not rerun the same command as new evidence.
14. Add a fixture or a test for the failure mode.
15. Update `eng/defects.json` with the evidence identity.

## Decision order

Use the first item that is actually suitable. Write why the ones above it are not.

1. Existing upstream behavior.
2. Upstream build configuration.
3. Native OS capability.
4. Existing shared portability layer.
5. A minimal patch that can go upstream.
6. A reusable compatibility implementation.
7. A toolkit patch for toolkit-owned behavior.
8. An application patch for application-owned behavior.

## False success

Reject the claim when the evidence is only one of these:

- The source compiles.
- A library is mapped.
- A process starts.
- A keymap file parses.
- Two outputs hash differently.
- A callback runs.
- An archive verifies.
- A document was edited.

The matching behavior check is still required.
