# Product profiles

Draft profiles for the three independent customer launchers. These are not runtime catalogs and contain no download locations or signing keys. Application names not previously confirmed by the owner are provisional. The executable must not be distributed until profile selection and verified catalog isolation are implemented.


## Source repository inventory

The `source_repositories` map belongs to its suite only and uses the planned
application names as keys. Each value records a public source fork or `null`
when the repository could not be verified. The names of published packages and
their signing identities require separate verification.

Audit as of 2026-12-05 (public GitHub repository and releases APIs):

- SO: SigmaWriter, SigmaGrid and SigmaDisplay match their planned upstream
  projects. SigmaPDF remains unresolved and is separate from DesignPDF.
- DO: DesignPDF maps to OpenW4/PdfDesign (PdfCraft). The provisional mappings
  AnimationDesign → OpenW4/XDesign (AniCraft) and GraphicDesign →
  OpenW4/PageDesign (DesignCraft) follow the upstream projects in the DO spec.
- AEO: AE-CAD maps provisionally to OpenW4/E-Cad (CADCraft). AE-Material maps
  to OpenW4/AE-Material (MaterialCraft). AE-Solid remains unresolved.

None of the 16 mapped forks returned a public GitHub release in this audit.
All entries remain planning metadata. Runtime enrollment requires a verified
W4 release, its assets and checksums, package identity, and catalog signing.
Do not use a fork's upstream releases as its W4 release source.
