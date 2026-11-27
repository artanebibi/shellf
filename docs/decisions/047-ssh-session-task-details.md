# 047 SSH session task: timeout pause, writer task, plain errors

- **Context:** Spec F2 "Connection" (connect timeout, keepalive), threading rules 2-3, and the logging rules (no hosts in messages).
- **Decision:** The connect timeout covers name lookup, TCP connect and key exchange, and stops counting while the host key prompt is open. Input and resizes go through their own task that owns the channel's write half, so waiting for the server's flow-control window never blocks reading output. Closing by the user sends an SSH disconnect (at most 2 s). Error texts are fixed plain sentences chosen by error kind; the OS text is never shown because it can contain the address.
- **Why:** A user reading a fingerprint must not hit a timeout; a large paste must not stall the terminal; tab messages and logs stay free of machine data.
