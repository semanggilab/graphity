# Historical graph and snapshots — T2.04

```bash
graphity snapshot create --workspace w --source backend --label release-1.4 [--revision <sha>]
graphity snapshot list   --workspace w [--source backend]
graphity snapshot query  --workspace w --snapshot release-1.4 "retry policy"
graphity snapshot diff   --workspace w release-1.3 release-1.4
graphity snapshot pin|unpin --workspace w release-1.4
graphity snapshot delete --workspace w release-1.3 --yes
graphity snapshot gc     --workspace w --keep-last 5 --yes
```

- Snapshots are immutable and content-addressed; unchanged files share storage.
- Historical results always say they reflect the graph at snapshot time and carry
  `partial` when files were stale at capture.
- Diff reports exact counts and capped (200) id lists of added/removed/changed
  files, nodes and edges.
- `gc` keeps pinned snapshots and the newest N per source, and deletes only
  unreferenced blobs. Snapshots are part of workspace backups.
- Not implemented: automatic retention, source-file restore, snapshot of a
  whole workspace in one call. See ADR-0004.
