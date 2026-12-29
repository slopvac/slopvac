<!-- rule: core:prose-craft.relative-date -->

<!-- silent: fp, this version names the artifact under build -->
Each wheel's own metadata names slopvac and this version.

<!-- fires: tp, this version as a relative time -->
This version fixes the crash.

<!-- fires: dropped shape (slopvac-8l4.24.138), a status cell with today is a relative date: the cell is right on the day it is written only, and no pattern tells it from "Due today" without hiding that true positive; write "on main" -->
| Item | State today |
|---|---|
| `conformance-contract` | Runs today. |

<!-- fires: tp, near miss for the dropped shape: a deadline cell with today -->
| Task | When |
|---|---|
| Renewal | Due today |

<!-- fires: tp, today in prose -->
The gate runs today.

<!-- fires: tp, this release or this version as the subject of a clause -->
The trial expires and this release removes the fallback.

<!-- fires: tp, this release or this version as the subject of a clause -->
Tests pass and this version ships the fix.

<!-- fires: tp, this release or this version as the subject of a clause -->
The loader changed and this release drops Python 3.9.

<!-- fires: tp, this release or this version as the subject of a clause -->
The flag moved and this version reads it from the config.

<!-- fires: tp, this release or this version as the subject of a clause -->
Upgrade now and this release keeps working.

<!-- fires: tp, this release or this version as the subject of a clause -->
The cache ships and this version adds a TTL.

<!-- fires: tp, this release or this version as the subject of a clause -->
Renewal is due tomorrow.

<!-- fires: tp, this release or this version as the subject of a clause -->
The old API goes and this release is the last with it.

<!-- fires: tp, this release or this version as the subject of a clause -->
Read the notes and this version will make sense.

<!-- silent: fp, this release or this version as a named object -->
Install the CLI and this version of the plugin.

<!-- fires: tp, a subject with an of-phrase before its verb (slopvac-8l4.24.146) -->
The trial expires and this release of the SDK removes the fallback.

<!-- fires: tp, a subject with an of-phrase before its verb (slopvac-8l4.24.146) -->
Tests pass and this version of the loader drops Python 3.9.

<!-- fires: tp, a subject with an of-phrase before its verb (slopvac-8l4.24.146) -->
The flag moved and this release of the CLI will read it from the config.

<!-- silent: fp, an of-phrase that ends the sentence is a named object -->
Build the wheel and this release of the library.

<!-- silent: fp, an of-phrase that ends the sentence is a named object -->
Pin the lock file and this version of the plugin for CI.

<!-- fires: tp, a subject with an aside after the comma -->
The trial expires and this release, unlike the last, removes the fallback.

<!-- fires: tp, a subject with an aside after the comma -->
The trial expires, and this release, unlike the last one, removes the fallback.

<!-- fires: tp, a subject with an aside in parentheses -->
The trial expires and this release (unlike the last one) removes the fallback.

<!-- silent: fp, this release or this version as a named object -->
Test the old build and this release.

<!-- fires: known fp, a named object before a comma reads like a subject before an aside -->
Compare main and this version, then decide.

<!-- silent: fp, this release or this version as a named object -->
The notes cover the CLI and this release; the site covers the rest.

<!-- silent: fp, this release or this version as a named object -->
The tag names this release.

<!-- silent: fp, this release or this version as the object of names -->
The metadata names this version.

<!-- silent: fp, this release or this version as the object of names -->
The header names this version for the reader.

<!-- fires: known fp, a named object before a comma reads like a subject before an aside -->
It names this release, not the next one.

<!-- fires: tp, names is a noun and this release is the subject of a clause -->
The names this release uses are stable.

<!-- fires: tp, names is a noun and this version is the subject of a clause -->
Old names this version dropped still resolve.

<!-- fires: tp, names is a noun and this release is the subject of a clause -->
The field names this release adds are listed below.

<!-- silent: fp, this release or this version as a named object -->
Build the wheel and this version from the same commit.

<!-- silent: fp, this release or this version as a named object -->
Pin the action and this version in the lock file.

<!-- silent: fp, a named object whose parenthesis holds only a version id and ends the clause (slopvac-sc49.57) -->
The diff spans 3.0.0 and this release (rc.12).

<!-- silent: fp, a named object whose parenthesis holds only a version id and ends the clause (slopvac-sc49.57) -->
The matrix covers 3.11 and this version (3.12).

<!-- silent: fp, the object of names with a version id in parentheses (slopvac-sc49.57) -->
The tag names this release (v3.0.0-rc.12).

<!-- silent: fp, a SemVer id with build metadata in parentheses (slopvac-sc49.57 review r6) -->
The tag names this release (v3.0.0-rc.12+build.5).

<!-- fires: tp, a SemVer id with build metadata before a subject that goes on (slopvac-sc49.57 review r6) -->
<!-- matches: this release -->
The trial expires and this release (v3.0.0-rc.12+build.5) removes the fallback.

<!-- silent: fp, a hyphen inside a SemVer prerelease identifier (slopvac-sc49.57) -->
The tag names this release (v3.0.0-rc-candidate.12+build.5).

<!-- fires: tp, a hyphenated prerelease id before a subject that goes on (slopvac-sc49.57) -->
<!-- matches: this release -->
The trial expires and this release (v3.0.0-rc-candidate.12+build.5) removes the fallback.

<!-- fires: tp, a version id in parentheses after a subject that goes on (slopvac-sc49.57) -->
<!-- matches: this release -->
The trial expires and this release (rc.12) removes the fallback.

<!-- fires: tp, a parenthesis that holds words, not a version id, at the end of the clause (slopvac-sc49.57) -->
<!-- matches: this release -->
The diff spans 3.0.0 and this release (the next one).

<!-- silent: fp, this release or this version as a named object -->
The matrix covers 3.11 and this version.

<!-- fires: tp, a deadline in a table -->
| Item | Due |
|---|---|
| Renewal | Tomorrow |

<!-- fires: tp, a relative release in a table -->
| Task | When |
|---|---|
| Drop Python 3.9 | Next release |
