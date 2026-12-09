Throwaway certificates for the https fetch tests: `ca.pem` is a test authority, `cert.pem` (localhost, 127.0.0.1) and
`other.pem` (other.test) are signed by it, and `key.pem` and `other-key.pem` are their private keys. They protect
nothing; the authority's own key was not kept.
