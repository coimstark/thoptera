# Code signing policy

| System | State |
|---|---|
| macOS | Signed ad hoc. No Developer ID, not notarized |
| Windows | Not signed |
| Linux | Not signed |
| All | SHA-256 checksums and a [build attestation](https://docs.github.com/en/actions/how-tos/secure-your-work/use-artifact-attestations/use-artifact-attestations) through Sigstore |

An ad-hoc signature shows that the app was not changed after it was signed. It does not say who signed
it. The attestation does: it ties each file to this repository, the commit and the workflow run.

Packages are built only by `.github/workflows/thoptera-release.yml`, on GitHub's own runners, from a
tag whose commit passed the tests. The workflow makes a draft; a maintainer looks at it and publishes it.

## Windows certificate

The project intends to apply to the [SignPath Foundation](https://signpath.org), which signs open-source
projects at no cost. It accepts projects that already have a release, so the first releases are
unsigned. The application has not been made, and nothing here is signed by SignPath.

## Roles

- Committers and reviewers: the maintainers of this repository. Changes by others are reviewed first.
- Approvers of releases: the owner of this repository.

Everyone in these roles uses multi-factor authentication.

## Privacy

See [PRIVACY.md](PRIVACY.md).
