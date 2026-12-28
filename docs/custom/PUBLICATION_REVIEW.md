# Public-source review

Publication is authorized by the repository owner. This is an unofficial fork; upstream copyright, license and third-party notices remain applicable.

## Review scope

Gitleaks 8.30.1 was downloaded from its upstream release and verified against the release SHA-256 list. Scanned Git patch history reachable from the two branches exposed by this personal origin: `main` and `feature/relay-environments`. Local-only upstream remote branches/tags are not pushed by this publication.

Initial findings were reviewed in context and all belong to the inherited `origin/main` ancestry. The exact reviewed fingerprints are in `.gitleaksignore`; entire test folders are not excluded. A subsequent scan reports no unreviewed findings. New staged changes are checked separately.

Inherited findings include synthetic API/test strings, encoded example deep links, privacy-filter fixtures, a WebSocket sample nonce, synthetic JWT data and an explicitly named test TLS private key. BrimDeck includes simulation key constants and privacy sentinel text. Test credentials and test TLS keys must never be used in production.

Operational profiles, real model credentials, user databases, private backups, build output and full real usage responses are not part of the new publication changes. B screenshots use synthetic acceptance data; A screenshots are attributed upstream assets. Some inherited history and old deployment notes contain machine-specific paths and historical private-repository status: these are development records, not deployment instructions. New users should start with README and [SETUP.md](SETUP.md).

## Limits

Secret scanning and contextual review reduce risk; they do not prove that every historical artifact is free of sensitive data and are not a security audit of dependencies or application behavior. This publishes source, not a universal installer, automatic update service, or private deployment backup. Existing maintainer scripts contain local assumptions and require adaptation.

To reproduce, run `gitleaks git --redact=100 --log-opts="main feature/relay-environments"` and `gitleaks git --staged --redact=100`. Investigate new findings instead of adding broad exclusions. Keep redacted reports local. See [safe update prompt](SAFE_UPDATE_PROMPT.md).

