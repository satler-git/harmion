# anti-webui-app (vendored)

Copy of `anti-webui-app` 0.1.0 from
`https://github.com/bea4dev/AntiWebUI` at rev
`6908e3119db4ecf7080f57de59870e083f2cbc98` (MIT OR Apache-2.0).

Only change: the runner no longer closes every window when the program's first
window closes. The thread now ends when the last window is closed, so Folio
Desktop can close any window while others stay open. The dependency entries
point at the same git rev as the rest of the workspace.
