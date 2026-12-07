# Swoopdl feature gaps

.

| Gap | What Swoopdl is missing | Code evidence |
| --- | --- | --- |
| Browser add-on distribution | Offer a release-signed Firefox XPI for permanent installation and a store install path for Chromium. | [Swoopdl packer](../tools/extension/pack.ps1), [Prism browser setup](https://github.com/FortoGraphy/prism-download-manager/blob/f9c64510efe4246e680873070c5fc17c9f80b522/app/src/views/BrowserConnect.tsx#L39), [Nexonic AMO workflow](https://github.com/nexonic-technologies/nexonic-download-manager/blob/9ad2e79bd5b24e9f5bed7218c13f6a0d90adedb7/.github/workflows/release.yml#L58) |
| Apple Silicon release readiness | Wire production signing and notarization into release CI. Verify installation, updates, and Safari integration. | [Swoopdl workflow](../.github/workflows/release.yml), [macOS build](../tools/installer/build-macos.sh#L95), [Prism workflow](https://github.com/FortoGraphy/prism-download-manager/blob/f9c64510efe4246e680873070c5fc17c9f80b522/.github/workflows/release.yml#L64) |
| Native mobile downloaders | Provide Android and iOS apps with their own background transfers and system share integration. | [Swoopdl remote](../crates/remote/src/lib.rs), [Nexonic Android manifest](https://github.com/nexonic-technologies/nexonic-download-manager/blob/9ad2e79bd5b24e9f5bed7218c13f6a0d90adedb7/android/app/src/main/AndroidManifest.xml), [iOS transfer](https://github.com/nexonic-technologies/nexonic-download-manager/blob/9ad2e79bd5b24e9f5bed7218c13f6a0d90adedb7/ios/NexonicKit/Downloader.swift#L5), [iOS targets](https://github.com/nexonic-technologies/nexonic-download-manager/blob/9ad2e79bd5b24e9f5bed7218c13f6a0d90adedb7/ios/project.yml#L64) |
