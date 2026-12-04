# Mimicord

blahh discord bad. A lightweight Discord client written in Rust.

## Build on Windows

Source upload is pending. With a local copy, install stable Rust and Visual Studio Build Tools with the Desktop development with C++ workload. Open PowerShell in the source folder and run:

```powershell
cargo build --locked --release --bins
```

The build outputs are in `target/release`. The installer needs a GitHub Release containing the app binaries.
