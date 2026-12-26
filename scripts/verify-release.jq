.verificationResult.statement.subject
| (map(select(.name) | {key: .name, value: ("sha256:" + .digest.sha256)}) | from_entries) as $assets
| any(.digest.sha1 == $release.sha) and $assets == $release.assets
