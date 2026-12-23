# 0723 — Large supervisors are group nodes with a count and an activity strip, opened in pages

**Status:** accepted
**Date:** 2026-12-23 · **Decided by:** implementing agent for E-06, under spec §13.0 · **Tickets:** E-06 · **Related:** E-02 (500 children per listing)

## Context
A DynamicSupervisor can have 10,000 children. Drawn one card each, they would bury the
rest of the tree; and the tree lists at most 500 children of one supervisor (E-02).

## Decision
- **Group.** A supervisor with more than 32 children is drawn as a stack of cards: its
  name, "N children", and an activity strip of 32 cells, each the worst state of a slice
  of its listed children (running, restarted this session, restarting or not running,
  exited). A crash in a group of 10,000 shows as a red cell without opening it.
- **Pages.** Opening a group shows its first 50 children and a "Show 50 more" node; each
  click opens 50 more. Children the tree did not list say so ("500 listed · 9,500 not
  listed (500 per supervisor)"): the graph never invents what the helper did not send.
- **Search and filters** match what the graph holds; a closed group's count is in its
  card.

## Alternatives considered
- **Always one card per child.** 10,000 cards at once is a wall: unreadable, and every
  frame would cull through them.
- **A threshold of 100.** Typical application supervisors have fewer than 30 children;
  32 keeps them open while pools and dynamic supervisors group.
- **Collapsing groups into a single "…" without a strip.** Loses the one thing a group
  must show at a glance: that something in it is failing.
