# One supervision turn

Any camera image is attached; `image` says which and why.

## The event

```json
{{event}}
```

## The situation when this turn began

`null` is unknown; `arrived_while_busy`: events no turn saw, oldest first.

```json
{{situation}}
```

## The print's facts

As the turn began; unseen events, newest first, but the one above.

```json
{{facts}}
```

## The whole context

```console
{{context_command}}
```

## The commands you may run

```console
{{commands}}
```

## Your actor

For every command whose usage lists `--actor`:

```console
--actor '{{actor}}'
```
