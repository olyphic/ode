---
kind: index
status: current
---

# Guides

Start here to use ode. These documents describe implemented behavior.

- [Interface and shortcuts](interface.md): build/run, navigation, commands,
  messages, media, appearance and supported native targets.
- [Keyboard configuration](keyboard-configuration.md): TOML bindings, chords,
  conditions, source layers and validation.
- [Accounts and security](accounts-and-security.md): session protection, unlock,
  recovery and storage boundaries.
- [Configuration manual](../ode.5): configuration keys and examples.
- [Command-line manual](../ode.1): invocation and CLI options.

## Common tasks

| Task | Read |
| --- | --- |
| Remap a shortcut or define a chord | [Keyboard configuration](keyboard-configuration.md) |
| Find shortcuts and message actions | [Navigation and editing](interface.md#navigation-and-editing) |
| Understand search/history limits | [Loaded conversation history](interface.md#loaded-conversation-history) |
| View images or play video | [Pictures, videos and web links](interface.md#pictures-videos-and-web-links) |
| Follow the terminal theme | [Appearance](interface.md#follow-the-terminal-and-system-appearance) |
| Restore encrypted message history | [History recovery](interface.md#restore-encrypted-history) |

For upcoming features, use [Planning](../planning/README.md). For implementation
contracts, use [Architecture](../architecture/README.md).

## Contributor workflows

- [Keyboard migration guidance for agents](keyboard-migration.md): investigating
  and correcting inconsistencies during the planned foundation migration. This
  is contributor guidance, not documentation of shipped keymap configuration.
