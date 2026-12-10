# Contributing to Fireplace

Thanks for wanting to help. Fireplace looks after people's save files, so the bar for
changes that touch backup, restore or the file system is high: they need tests.

## Getting set up

Requirements and commands are in the README under [Run it](README.md#run-it). In short:

```powershell
npm install
npm run dev        # the desktop app with live reload
npm run dev:web    # the interface alone in a browser, with mock data (no Rust needed)
npm test           # interface tests, then all Rust tests
```

You do not need Google credentials to work on Fireplace. The Drive code is tested against
an in-memory stand-in (`fireplace-core/src/fake_drive.rs`). To try Drive for real, create
your own OAuth client as described in [Connect Google Drive](README.md#connect-google-drive),
and point a test copy at its own data folder with `FIREPLACE_DATA_DIR`.

## Where things go

- Real logic lives in `src-tauri/crates/fireplace-core` (no Tauri or UI dependencies) and is
  unit-tested there.
- `src-tauri/src` is the desktop shell: commands validate their input, then call `app.rs`.
- `src/` is the React interface and holds presentation only.

The README's [How it is put together](README.md#how-it-is-put-together) has the full map.

## Pull requests

1. Open an issue first for anything larger than a small fix, so we can agree on the approach.
2. Keep a pull request to one change. Add or update tests for behaviour you change.
3. Run `npm run typecheck` and `npm test` before pushing; CI runs the same on Windows.
4. Describe what you changed and how you checked it. Include a screenshot for UI changes.

Ground rules that are not up for negotiation:

- Never commit credentials, tokens, client secrets or signing keys.
- Restore must stay all-or-nothing and must only ever write inside a game's configured
  save folders.
- The web view gets no new file-system, shell or HTTP permissions; add a Rust command instead.

## Reporting bugs

Use **Settings → About & diagnostics → Copy diagnostics** and paste the result into the
issue. It already leaves out tokens, email addresses and your Windows user folder, but
read it before posting.

By contributing you agree that your contribution is licensed under the [MIT License](LICENSE).
