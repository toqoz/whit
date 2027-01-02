Before changing a state machine or its model, read [VERIFICATION.md](VERIFICATION.md).

No push or pull request starts the checks that need an Apple silicon Mac,
and the Check workflow runs Swift only on Linux, without SwiftUI or Xcode.
Before pushing a change they cover, run the matching checks of
[ci.yaml](ci.yaml) as [DEVELOPMENT.md](DEVELOPMENT.md#run-the-mac-checks)
describes, and report any part you could not run as unverified. The UI tests of
the Mac app are not in ci.yaml and need [a run by hand](DEVELOPMENT.md#check-the-mac-app-by-hand).
