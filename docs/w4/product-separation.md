# Product separation — phase 2

The integration base retains the original catalog and package verification until W4 application repository URLs, signing identities and release metadata are supplied and verified. The new Rust product module explicitly identifies three product repositories and their planned application membership; unknown suites are rejected. Membership is not an installation grant. The current desktop runtime is still an upstream engineering preview and must not be distributed.

## Next implementation acceptance criteria
- Product-specific catalog with verified release metadata and no fallback to unrelated upstream applications.
- Unique OS identifiers, installer identities and local data directories per product.
- Product-specific self-update source and original artwork; preserve attribution.
- Test catalog isolation in desktop, web and installation paths; releases only from product repositories.

## Remote access
The connector still reports pull=true and push=false. The requested C:\\W4 checkout is denied by the execution environment; local GitHub CLI returns HTTP 401. No remote changes were made.
