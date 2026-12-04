-- Step 5 review: the Verdict log is append-only, and a trigger already refuses
-- UPDATE; TRUNCATE skips row triggers, so it needs a statement trigger too.
-- DELETE stays allowed on purpose: DELETE /v1/me cascades an account's
-- bundles (and so their Verdicts) away, and a row-level DELETE guard would
-- block that.
CREATE TRIGGER verdicts_no_truncate BEFORE TRUNCATE ON verdicts
    FOR EACH STATEMENT EXECUTE FUNCTION verdicts_are_append_only();
