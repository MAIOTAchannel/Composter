# Releasing Composter

The [Release workflow](../.github/workflows/release.yml) builds the default
`composter-server` binary on GitHub-hosted Windows Server 2025 and Ubuntu
24.04 x64 runners. Only a pushed version tag can start signing and create
a **draft pre-release**. Publication remains a maintainer decision.

## Before a tag

1. Review the proposed commit, update the workspace version and Cargo.lock
   together, and merge it into `main`. Check CI and run the full test suite
   with the [local inputs](../PUBLIC_BUILD.md). The packaging jobs do not
   run the full test suite.
2. Check the input revisions in [release_inputs.py](../tools/release_inputs.py)
   and the hashes in [prepare_java_reference.py](../tools/prepare_java_reference.py).
   Both runner types fetch the official server bundle, Vineflower and the
   three pinned Bedrock repositories, then run the two local generators.
   The task requires permission to use these inputs on hosted runners.
   No Minecraft EULA acceptance is automated.
3. Run **Actions → Release → Run workflow** on the reviewed branch.
   Confirm both jobs print a package digest and finish successfully.
   Manual runs discard the archives and skip uploads, attestations and drafts.
4. Review redistribution rights for the embedded generated tables, Rust
   dependencies and notices **before pushing a tag**. In a public repository
   the intermediate Actions artifacts can be downloaded during their one-day
   retention period, even while the release is a draft. Attestations also
   become public. If permission is unclear, stop before tagging.

## Tagged build

Push a new protected tag in the form `v<workspace version>` at the reviewed
commit. Both jobs require that commit to be reachable from `origin/main`
and the tag to match Cargo.toml exactly. Check the tag target before pushing.
Do not move or reuse release tags.

The workflow builds with Rust 1.100.1, JDK 25, Python 3.12 and
`cargo build --locked --release -p composter-server`. The archives contain
the executable, startup instructions, documentation and notices. Raw
reference inputs, game JARs, local worlds and the optional bridge are
excluded. A separate job downloads both archives, generates
`SHA256SUMS.txt`, signs provenance for all three files with
[GitHub artifact attestations](https://github.com/actions/attest),
then creates the draft with generated notes. This signature covers the
downloaded files. Windows Authenticode signing is outside this workflow.

## Review the draft

Download all three assets into a clean directory. With GitHub CLI installed,
set `tag` to the actual release tag in Bash, then run the following commands.

```bash
repo=MAIOTAchannel/Composter
version=${tag:?Set tag to the reviewed version tag}
for asset in SHA256SUMS.txt "composter-${version#v}-windows-x86_64.zip" "composter-${version#v}-linux-x86_64.tar.gz"; do
  gh attestation verify "$asset" --repo "$repo" \
    --signer-workflow "$repo/.github/workflows/release.yml" \
    --source-ref "refs/tags/$tag" || exit 1
done
sha256sum --check SHA256SUMS.txt
```

Inspect the archive contents and licenses. Start each binary in a fresh,
writable directory on its target OS, check the advertised client versions
and try a clean console shutdown with `stop`. Record test coverage, migration
steps, platform requirements and known limitations in the draft. Confirm
the commit, release flags and redistribution review before publishing.

If a job fails, check whether a partial draft exists before retrying.
The workflow does not overwrite an existing release. Leave any incomplete
draft unpublished. Use a new version for corrections to a published release.
The locally packaged v0.1.0 predates this workflow. Follow
[PUBLIC_BUILD.md](../PUBLIC_BUILD.md#preparing-a-release) for its verification.
