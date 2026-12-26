# Thoptera certificate patch

This is `t8y2/mysql_async` at `9841c72453e613c0ea5b3bbda703e7ca9a562440`, the revision DBX
v0.6.85 pins, without its `tests` and `test` folders.

One change, in `src/io/tls/rustls_io.rs`: a certificate issued for another name is recognised
by its error variant. The pinned revision looks for the text `NotValidForName`, which rustls
0.23 no longer uses, so `verify_ca` without `verify_identity` refused such certificates.

The fork's `master` has the same fix (`140226cb`) but not DBX's two login patches. Remove this
copy when DBX pins a revision that contains the fix.
