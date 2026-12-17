# License and release status

The owner has authorized a source-available license permitting use, modification,
and redistribution subject to restrictions on resale and use in sold products or
services. See `LICENSE` for the actual terms. This is a custom license, not an
OSI-approved open-source license. Legal review is recommended before relying on it.
The owner retains the ability to grant additional permissions in a signed written
agreement.

The repository is public. A release process now exists (`install.sh`, `install.ps1`,
`.github/workflows/release-public.yml`), but it publishes nothing until the owner sets the
repository variable `KORTEX_PUBLIC_RELEASE_APPROVED=true` and pushes a version tag.
Workspace crates remain `publish = false`. Historical documentation that calls the
repository private or says no use is permitted predates this license change and
must not be treated as the current license. Third-party dependencies retain their
own licenses and notices.
