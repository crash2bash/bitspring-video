# BitSpring Video in the Microsoft Store

The Store build is an MSIX package of the Windows application, the same folder that
`scripts/release-windows.sh` makes for the zip, with a manifest and logos added by
`pack-msix.ps1`. The Store signs it, so it needs no certificate of ours, and Windows shows no
warning about an unknown publisher. It runs as an ordinary desktop program (`runFullTrust`).

What is different inside the package (`windows/BitSpringVideo/StorePackage.cs`):

- the kinds of file it opens are in the manifest, and the registry is left alone;
- films it is started for come from Windows, several at once where several were picked;
- the settings, the history and the caches lie in the package's own folder (`LocalState`) and go
  when it is removed. A copy unpacked from the zip on the same computer keeps its own.

## Build

The `Microsoft Store package` workflow builds it on GitHub: our libraries (the first time takes
long, then they are kept), the player, the package. It installs a copy signed with a throwaway
certificate, opens a film through its file type, looks for the film in the history, and runs the
App Certification Kit. Its artifacts:

| Artifact | What for |
|---|---|
| `BitSpringVideo-msix-x64` | the package for Partner Center, unsigned |
| `BitSpringVideo-source` | the source of everything in it (only when started by hand) |
| `opened-from-package` | the player as it stood on the screen with the film |
| `wack-report` | what the certification kit said |

On a Windows computer: `scripts/build-libraries-windows.sh` and `scripts/release-windows.sh` as in
[REFERENCE.md](../../REFERENCE.md#building-windows), then `packaging\msstore\pack-msix.ps1`, which
needs the Windows SDK. The package comes out in `target\msstore`.

## Steps

1. **Name.** Partner Center, Apps and games, New product, MSIX or PWA app: reserve
   `BitSpring Video`. The manifest's display name has to be a reserved one.
2. **Identity.** Product management, Product identity: put `Package/Identity/Name` into
   `identity.json` and set `reserved` to true. Check the other two against what is there.
3. **Version.** `version` in `identity.json`. Every submission needs a higher one, the first
   number cannot be 0, and the Store keeps the fourth.
4. **Package.** Start the workflow by hand on the commit that is to be released, and upload the
   `.msix` from it.
5. **Source.** Publish `BitSpringVideo-source` with a GitHub release of the same commit before the
   package goes live: the GPL and the LGPL ask for it.
6. **Listing**, properties and age rating as below, then submit.

## Before the first submission

- [ ] Sound judged on a real Windows computer. It never has been (REFERENCE.md, Windows).
- [ ] The package itself tried on a real Windows computer: HDR, RTX Video, a film opened from
      Explorer, a television let in.
- [ ] The licence question about Microsoft's components settled in `NOTICE` (below).
- [ ] The privacy page with its Windows section deployed.
- [ ] Screenshots, at least four, 1366×768 or larger, PNG. Only films that may be shown.

**The licence.** The player is under the GPL, version 3, and the package carries the Windows App
SDK, which is under Microsoft's own licence. The GPL lets the owner of the code permit that
combination in words of their own (section 7). Until `NOTICE` says so, people who pass the
package on have no such permission. Only the owner of the code can decide it.

## Properties

| Field | Value |
|---|---|
| Category | Photo & video |
| Privacy policy | https://video.bitspring.app/privacy/ |
| Website | https://video.bitspring.app/ |
| Support | the same contact as BitSpring's |
| Price | Free, all markets |
| Age rating (IARC) | Utility; the player has no films, no chat, no purchases of its own |
| System requirements | Windows 10 version 2004 or later, x64. Recommended: an HDR display, a graphics card with hardware decoding |

## Listing

[en-US](listing/en-US.json) and [ru-RU](listing/ru-RU.json): the two languages the interface
speaks, and the two the manifest names. `licenseTerms` goes into Additional license terms.
The 300×300 tile is in `listing/logos`.

**Why runFullTrust** (Submission options):

```
BitSpring Video is an ordinary desktop program (WinUI 3 with a native core). It opens video files the user picks anywhere on the computer and reads the subtitle and sound files that lie beside them, draws through Direct3D 11 with the graphics card's own video processing, and, when the user switches it on, shares folders the user chose with a television on the home network.
```

**Notes for certification:**

```
BitSpring Video is a player for the user's own video files. It has no account, no purchases and no content of its own, and it does not use the internet.

To try it: open any MKV, MP4, MOV or WebM file, from the window or from Explorer with "Open with". HDR output needs an HDR display with HDR switched on in Windows; on any other display HDR films are brought down to SDR. The mark at the top right opens the signal panel, which says what is done to the picture.

Local network: sharing films with a television is off until it is switched on in the television panel. It serves the folders the user added there, for reading only, to televisions the user let in, and needs BitSpring Video for Android TV (https://play.google.com/store/apps/details?id=app.bitspring.video) on the other side. The two inbound firewall rules in the manifest, for private networks, are for this.

Neural upscaling, smooth movement and RTX Video are off by default and need a capable graphics card.

Settings, About: the version, the licences, the source code and the privacy policy.
```
