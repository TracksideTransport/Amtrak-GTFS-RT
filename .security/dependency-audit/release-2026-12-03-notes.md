# Release audit notes: v0.11.0 (2026-12-03)

- **Audit:** `release-2026-12-03.json` and `release-2026-12-03.md`, release mode, completed
  2026-12-03T18:53:37Z.
- **Revision:** `main` at `77c1699` (merge of #182) plus the v0.11.0 release metadata and the
  lockfile updates below.
- **Inputs:**
  - `--reachability .security/risk-acceptance/evidence/2026-11-cargo-reachability.json`
  - `--acceptance .security/risk-acceptance/2026-11-cargo-dependencies.json`
- **Inventory:** complete, crates.io packages, fingerprint `5821654495d1…`.
- **Result:** **WARNINGS**, exit 0. 0 blocked, 43 warnings, every one accepted. KEV: none.

## Against the v0.10.0 release audit (2026-11-21)

1. **A first run on the unchanged lockfile found two new advisories**, 45 warnings in all, that the
   acceptance does not cover. Both have patch-level fixes, so they were fixed, not accepted:
   - `cookie` 0.18.1 to 0.18.3 (RUSTSEC-2026-0594), reached through `reqwest` 0.13.5;
   - `url` 2.5.8 to 2.5.9 (RUSTSEC-2026-0592, stack overflow on nested `blob:` URLs), with
     `form_urlencoded` 1.2.2 to 1.2.3, which `url` pulls in.
2. **The 43 records are the same advisories as v0.10.0**, all covered by the 2026-11 acceptance,
   which runs through 2027-02-12.
3. **Three NVD lookups were `partial`** ("NVD CVSS container version is invalid"). The advisories
   they concern were already in the v0.10.0 audit.

`THIRD_PARTY_LICENSES.html` is regenerated for this release with `scripts/generate-third-party-licenses.sh`.
