# reference-vectors

A small C# program that drives NexusForever's **compiled** assemblies and records their exact outputs in
`vectors/nexusforever-16042.json`. StarCore's tests compare the Rust implementation against this file, so the port stays
byte-identical with NexusForever (and therefore with what the WildStar client accepts).

What it records:

- SRP6: complete exchanges (salt, verifier, server secret `b`, client secret `a`, A, B, u, S, session key K, M1, M2),
  with the client side reconstructed from the server equations and accepted by NexusForever's `Srp6Provider`;
- `PacketCrypt`: keys and encrypted samples for the build key and a session-key key;
- RC4 (`Arc4Provider`) key stream;
- bit-stream encodings (`GamePacketWriter`): integers of odd widths, strings, packed floats;
- complete auth-server frames (`ServerHello`, encrypted `ServerAuthDenied`, `ServerRealmMessages`, `ServerRealmInfo`…)
  and a `ClientHelloAuth` as the client sends it;
- STS replies exactly as `StsSession` writes them.

The server secret and the GUIDs are random, so every run produces different (equally valid) vectors.

## Running

Requires the .NET 11 SDK and a published NexusForever build (by default `..\..\..\Server\bin`, the StarHome layout).
Nothing in the NexusForever tree is built or modified.

```powershell
dotnet run --project tools/reference-vectors -c Release -- vectors/nexusforever-16042.json
```

Another NexusForever build: add `-p:NexusForeverBin=<folder containing AuthServer\ and StsServer\>`.
