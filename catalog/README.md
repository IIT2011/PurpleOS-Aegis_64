# Application catalog

`applications.json` is the central, discovery-only catalog of PurpleOS
applications after the 2026-12-14 category-wise repository migration.
It references the category repositories
(`IIT2011/PurpleOS-Aegis64-{Browsers,Office,Media,Development,Graphics,Internet,Games,Utilities}`)
without duplicating application sources. The source-of-truth catalog
data (ids, versions, capabilities, release status) is derived from
`manifests/applications/catalog.toml` in `IIT2011/Aegis_Purple-Applications`
at `fd4a4d4e18`; that repository remains intact as the recovery archive.

Status vocabulary (`port_status`):

- `source-available` — source present in its category repository.
- `port-in-progress` — port actively incomplete (Firefox/Gecko).
- `builds-successfully` — known to build for `x86_64-unknown-none`.
- `runs-successfully` — additionally observed running on the desktop.
- `production-ready` — reserved for owner-signed stable releases;
  no entry currently claims it.

`release_status` mirrors the source catalog.toml `status` field
(currently `unreleased` for every entry: no owner-signed stable bundle
has been recorded there yet). Authenticity is never derived from this
file: bundles are verified by APAPP200 signatures against the
Creator-signed trust policy in-kernel (AegisDetect).
