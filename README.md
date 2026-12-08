# Beta update manifests

This branch holds the update manifests that beta copies of Arrumo read. The release workflow replaces them. It is not a download: get Arrumo from the [releases page](../../releases).

- `app/latest.json`: read by Arrumo AI Video Editor Beta, the separate beta app. Replaced each time a beta is released.
- `latest.json`: read by beta 0.2.0, which shared the stable app's identity. Replaced by each stable release, so those copies move onto stable.

Stable copies never read this branch.
