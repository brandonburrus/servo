---
type: Log Entry
---

- The [Linux sandbox](../tech/executors.md#linux-containment) holds the network mode `allowlist`, the ports of jobs, and
  `network.connect` ([ADR-0165](../adr/0165-servo-carries-a-linux-commands-connections.md)), and the
  [check script](../tech/automations.md#a-check-script) of an automation. With the network open, a command still reaches Servo's own web port.
