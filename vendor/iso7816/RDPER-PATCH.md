# Local compatibility patch

Based on iso7816 0.1.4 from https://github.com/trussed-dev/iso7816.
Published crate checksum: cd3c7e91da489667bb054f9cd2f1c60cc2ac4478a899f403d11dbc62189215b0.

The manifest requires heapless >=0.9.4 to remove RUSTSEC-2026-0574 through RUSTSEC-2026-0582. The optional heapless-bytes integration is upgraded to 0.5, matching the newer heapless API. This keeps the API expected by winscard 0.5/SSPI 0.24 while removing the affected collection dependency. Smartcard authentication is not exposed by rdper.

`src/command.rs` maps heapless's new `CapacityError` to the unit-error API expected by existing callers. No other Rust source changes are made.

Keep the patch until winscard/SSPI supports the newer upstream iso7816 release. Run the application regression suite and the dependency policy when changing this patch. Upstream source retains its Apache-2.0 OR MIT license.
