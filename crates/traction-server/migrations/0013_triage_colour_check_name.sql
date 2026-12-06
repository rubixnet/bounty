-- Migration 0010 renamed `triage_decisions.verdict` to `colour` but left the
-- CHECK constraint under its old name. Rename it to match (GLOSSARY: a
-- "Verdict" is only the human reviewer's decision). Metadata only.
ALTER TABLE triage_decisions
    RENAME CONSTRAINT triage_decisions_verdict_check TO triage_decisions_colour_check;
