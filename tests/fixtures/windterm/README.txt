Synthetic WindTerm session files for the importer tests.

They are NOT copies of real exports. They were written by hand from the key
names WindTerm uses in its own issue tracker (session.label, session.target,
session.port, session.protocol, session.group, session.uuid,
session.autoLogin, ssh.x11, session.icon, ...). Host names use example.com /
example.net and the documentation address ranges (192.0.2.0/24,
198.51.100.0/24, 203.0.113.0/24). The session.autoLogin values are random
placeholder strings, not encrypted credentials.

user.sessions          flat array, WindTerm 2.x style (profiles/default.v10)
legacy.v9.sessions     an older, smaller profile used to check the newest wins
nested.json            folder/children layout, comments, trailing commas
invalid.sessions       broken JSON
