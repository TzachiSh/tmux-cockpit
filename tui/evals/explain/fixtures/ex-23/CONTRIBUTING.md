# Contributing to atlas

## Branches

- `main` moves only when a release is cut. Never open a pull request against it.
- Open every pull request against `integration`. CI deploys that branch to the
  preview site after each merge.
- There is no `develop` branch any more. It was folded into `integration` in
  March, and pushes to it are rejected.

## Pull request titles

Start the title with the area in brackets, as in
`[search] keep the last page whole`.

## Before you push

Run `npm test` and `npm run lint`. Both run again in CI.
