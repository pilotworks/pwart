# Releasing

Eight crates are published, always together and with the same version: `pwart`, and `pwart_core`, `pwart_raster`, `pwart_text`, `pwart_hal`, `pwart_gpu`, `pwart_wgpu`, `pwart_metal`. Programs only use the first one. The others exist because Cargo has no private crates. They need each other in exactly the same version, so that they can change freely.

Everything else has `publish = false`.

## Steps

1. Set the version in `Cargo.toml`: once for the workspace, and in the eight dependencies above. Also in `crates/pwart/README.md`.
2. Put the version and the date into `CHANGELOG.md`.
3. Commit, push, and wait until CI is green.
4. Try it. This builds every package as it will be uploaded, and uploads nothing:

   ```bash
   cargo publish --workspace --dry-run
   ```

5. Sign in once with `cargo login`, with a token from <https://crates.io/settings/tokens>.
6. Publish. Cargo finds the right order by itself:

   ```bash
   cargo publish --workspace
   ```

   **Only the first time,** this does not work in one go: crates.io accepts five new crates at once, and then one every ten minutes. Begin with five, and add the others one by one, ten minutes apart, in this order:

   ```bash
   cargo publish -p pwart_core -p pwart_hal -p pwart_metal -p pwart_raster -p pwart_text
   ```

   ```bash
   cargo publish -p pwart_wgpu
   ```

   ```bash
   cargo publish -p pwart_gpu
   ```

   ```bash
   cargo publish -p pwart
   ```

7. Tag the commit, and push the tag:

   ```bash
   git tag v0.1.0-alpha.1
   ```

**A version cannot be replaced or deleted.** `cargo yank` only stops new programs from using it. After a mistake, publish the next version.

## Alpha versions

Cargo never picks an alpha version on its own: `pwart = "0.1"` does not find it, only the full version does. Between two alpha versions, everything may change, without `#[deprecated]` before it.
