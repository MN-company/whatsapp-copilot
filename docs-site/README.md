# Bea documentation site

Run `npm test` from this directory. The version is read from native/Cargo.toml, the tool catalog from native/mcp-catalog.json, and the adaptive core from native/src/mcp.rs. No manually maintained duplicate catalog. The site has no private backend, credentials or runtime access. Deploy the site with the repository's native source available to the build. Vercel and the documentation CI validate the exact catalog, links, agent manifest and generated guides.
