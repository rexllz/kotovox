# Reporting a problem

Use **Security → Report a vulnerability** on the repository to send a private
report. If the private form is unavailable, ask the maintainer for a private
channel without disclosing the issue and wait for confirmation before sharing
details. Keep findings out of issues, pull requests, discussions, commit
messages and CI logs.

Copy the [private template](ci/private-report.md) outside the checkout,
for example to `draft.private-report.md`. Keep the tracked template unchanged.
Use invented examples and a fresh profile. Never include recordings,
transcripts, surrounding text, logs, credentials, paths, screenshots,
word lists or personal memory. Review each
line manually before sending. Local files can be read by other processes
under the same account.

## Rehearse locally

Run `cargo run --offline --locked -p kotovox-cli --example ci -- report` with
cached dependencies. The rehearsal uses a new owner-only temporary directory,
checks an invented report and removes it. It reads no user settings and
contacts no one. The compiled example embeds the template, so its
`report` command also works offline without the source directory. Rebuild
the example after changing the template. This rehearsal does not test
delivery or enable a GitHub feature.
To check failure handling, run
`cargo test --offline --locked -p kotovox-cli --example ci`. The test
rejects missing or repeated headings, checks cleanup on error and
verifies that a pre-existing draft survives a directory collision.

Maintainers should acknowledge the report privately, reproduce with synthetic
input in isolation, agree on a disclosure timeline and privately verify the fix.
Delete the local draft when it is no longer needed.

## What to know before you rely on it

- **Local only.** Nothing that runs after installation contains network code.
  Only the installer downloads, and it checks each file against a pinned checksum.
- **Not sandboxed.** The typing library runs inside fcitx5 and the voice helper
  runs as a separate process with your permissions. Models, dictionaries and
  configuration are trusted inputs.
- **Password fields depend on the application.** A field marked as password or
  sensitive bypasses conversion, voice and learning. XIM on X11 can miss that
  flag, so use a direct keyboard layout for secrets there.
- **Learned spellings are plaintext.** Spelling memory is on by default and is
  stored unencrypted in your state directory. Any process running as you can read it.
- **Recording is opt-in.** Audio samples, edit samples and pronunciation
  templates are three separate switches, all off by default.
  `kotovox-voice --status` shows which are on.

[Trust boundaries and local data](docs/security.md) has the full details:
what each component reads, what it keeps, the limits and how to erase it.

This project is a developer preview. No independent audit or supported release branch is claimed.
