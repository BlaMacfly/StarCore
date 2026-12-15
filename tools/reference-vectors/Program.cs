// Reference vector generator: drives the compiled NexusForever assemblies and records their exact outputs so that the
// Rust port (StarCore) can be checked byte for byte.
using System.Numerics;
using System.Reflection;
using System.Security.Cryptography;
using System.Text;
using System.Text.Json;
using System.Text.Json.Nodes;
using System.Xml;
using NexusForever.Cryptography;
using NexusForever.Network;
using NexusForever.Network.Auth.Message.Model;
using NexusForever.Network.Auth.Static;
using NexusForever.Network.Message;
using NexusForever.Network.Message.Model;
using StsWritable = NexusForever.Network.Sts.IWritable;
using NexusForever.Network.Sts.Model;
using NexusForever.StsServer.Network.Packet;
using NetMessage = NexusForever.Network.Message.Model.Shared.Message;
using W = NexusForever.Network.World.Message.Model;
using WStatic = NexusForever.Network.World.Message.Static;
using GS = NexusForever.Game.Static;
using Microsoft.Extensions.DependencyInjection;
using NexusForever.Network.World.Chat;
using WE = NexusForever.Network.World.Entity;
using WEC = NexusForever.Network.World.Entity.Command;
using WChat = NexusForever.Network.World.Chat.Model;
using EC = NexusForever.Game.Static.Entity.Movement.Command.EntityCommand;

static string Hex(byte[] b) => Convert.ToHexString(b);
static byte[] Pattern(int length, int mul, int add) => Enumerable.Range(0, length).Select(i => (byte)((i * mul + add) & 0xFF)).ToArray();

var root = new JsonObject();

// ---------------------------------------------------------------- SRP6
{
    MethodInfo hashMethod = typeof(Srp6Provider).GetMethod("Hash", BindingFlags.NonPublic | BindingFlags.Static);
    MethodInfo interleave = typeof(Srp6Provider).GetMethod("ShaInterleave", BindingFlags.NonPublic | BindingFlags.Static);
    FieldInfo bField = typeof(Srp6Provider).GetField("b", BindingFlags.NonPublic | BindingFlags.Instance);
    BigInteger Hash(bool reverse, params BigInteger[] v) => (BigInteger)hashMethod.Invoke(null, new object[] { reverse, v });
    BigInteger N = Srp6Provider.N, g = Srp6Provider.g;
    BigInteger Mod(BigInteger x) => ((x % N) + N) % N;

    var cases = new JsonArray();
    var inputs = new (string login, string password)[]
    {
        ("joueur@starhome.local", "MotDePasse123"),
        ("a@b.c", "x"),
        ("test@test.com", "été!"),
        ("player@starcore.dev", "correct horse battery staple"),
    };

    int index = 0;
    foreach ((string login, string password) in inputs)
    {
        for (int round = 0; round < 4; round++, index++)
        {
            byte[] s = Pattern(16, 17 + index, 3 + index);
            byte[] vSigned = Srp6Provider.GenerateVerifier(s, login.ToLower(), password);
            var server = new Srp6Provider(login, s, vSigned);
            byte[] B = server.GenerateServerCredentials();
            var b = (BigInteger)bField.GetValue(server);

            // client side (what WildStar does), reconstructed from the server equations
            byte[] aBytes = Pattern(32, 29 + index, 11 + round);
            var a = new BigInteger(aBytes, true);
            BigInteger A = BigInteger.ModPow(g, a, N);
            byte[] P = SHA256.HashData(Encoding.UTF8.GetBytes($"{login.ToLower()}:{password}"));
            BigInteger x = Hash(true, new BigInteger(s, true), new BigInteger(P, true));
            BigInteger k = Hash(true, N, g);
            BigInteger Bi = new BigInteger(B, true);
            BigInteger u = Hash(true, A, Bi);
            BigInteger Sc = BigInteger.ModPow(Mod(Bi - k * BigInteger.ModPow(g, x, N)), a + u * x, N);
            var Kc = (BigInteger)interleave.Invoke(null, new object[] { Sc });
            BigInteger M1 = Hash(false, Hash(false, N) ^ Hash(false, g),
                new BigInteger(SHA256.HashData(Encoding.UTF8.GetBytes(login)), true), new BigInteger(s, true), A, Bi, Kc);

            server.CalculateSecret(A.ToByteArray(true));
            byte[] K = server.CalculateSessionKey();
            bool ok = server.VerifyClientEvidenceMessage(M1.ToByteArray(true));
            byte[] M2 = ok ? server.CalculateServerEvidenceMessage() : Array.Empty<byte>();

            byte[] sBytes = Sc.ToByteArray(true);
            cases.Add(new JsonObject
            {
                ["login"] = login,
                ["password"] = password,
                ["salt"] = Hex(s),
                ["verifier"] = Hex(vSigned),
                ["b"] = Hex(b.ToByteArray(true)),
                ["B"] = Hex(B),
                ["a"] = Hex(aBytes),
                ["A"] = Hex(A.ToByteArray(true)),
                ["u"] = Hex(u.ToByteArray(true)),
                ["S"] = Hex(sBytes),
                ["S_has_zero_byte"] = Array.IndexOf<byte>(sBytes, 0) >= 0,
                ["K"] = Hex(K),
                ["M1"] = Hex(M1.ToByteArray(true)),
                ["M1_verified"] = ok,
                ["M2"] = Hex(M2),
            });
        }
    }
    root["srp6"] = cases;
}

// ---------------------------------------------------------------- PacketCrypt
{
    var crypt = new JsonObject();
    ulong authKey = PacketCrypt.GetKeyFromAuthBuildAndMessage();
    byte[] sessionKey = Pattern(16, 7, 1);
    ulong ticketKey = PacketCrypt.GetKeyFromTicket(sessionKey);
    crypt["auth_key"] = authKey.ToString("X16");
    crypt["session_key"] = Hex(sessionKey);
    crypt["ticket_key"] = ticketKey.ToString("X16");

    var samples = new JsonArray();
    foreach ((string name, ulong key) in new[] { ("auth", authKey), ("ticket", ticketKey) })
    {
        var pc = new PacketCrypt(key);
        foreach (int length in new[] { 1, 7, 8, 9, 16, 31, 100, 257 })
        {
            byte[] plain = Pattern(length, 31, 7);
            byte[] enc = pc.Encrypt(plain, plain.Length);
            byte[] dec = pc.Decrypt(enc, enc.Length);
            if (!dec.SequenceEqual(plain))
                throw new Exception("PacketCrypt round trip failed");
            samples.Add(new JsonObject
            {
                ["key"] = name,
                ["plain"] = Hex(plain),
                ["encrypted"] = Hex(enc),
                ["decrypt_of_plain"] = Hex(pc.Decrypt(plain, plain.Length)),
            });
        }
    }
    crypt["samples"] = samples;
    root["packet_crypt"] = crypt;
}

// ---------------------------------------------------------------- RC4 (Arc4Provider)
{
    byte[] key = Pattern(64, 13, 5);
    var rc4 = new Arc4Provider(key);
    byte[] first = new byte[100];
    byte[] second = Pattern(200, 3, 1);
    byte[] secondPlain = (byte[])second.Clone();
    rc4.Encrypt(first);
    rc4.Encrypt(second);
    root["arc4"] = new JsonObject
    {
        ["key"] = Hex(key),
        ["first_plain"] = Hex(new byte[100]),
        ["first_encrypted"] = Hex(first),
        ["second_plain"] = Hex(secondPlain),
        ["second_encrypted"] = Hex(second),
    };
}

// ---------------------------------------------------------------- bit stream primitives
byte[] Bits(Action<GamePacketWriter> write)
{
    using var stream = new MemoryStream();
    using var writer = new GamePacketWriter(stream);
    write(writer);
    writer.FlushBits();
    return stream.ToArray();
}

{
    var bits = new JsonObject
    {
        ["mixed"] = Hex(Bits(w =>
        {
            w.Write(true); w.Write(5u, 3u); w.Write(0x1234u, 13u); w.Write((byte)0xAB); w.Write(false);
            w.Write(0x0123456789ABCDEFul); w.Write(-2, 32u); w.Write(1.5f); w.Write(-0.25d); w.Write((ushort)0xBEEF, 16u);
        })),
        ["string_short"] = Hex(Bits(w => w.WriteString("Hello"))),
        ["string_long"] = Hex(Bits(w => w.WriteString(new string('x', 200)))),
        ["wide_short"] = Hex(Bits(w => w.WriteStringWide("Étoile ✦"))),
        ["wide_long"] = Hex(Bits(w => w.WriteStringWide(new string('é', 130)))),
        ["wide_unaligned"] = Hex(Bits(w => { w.Write(true); w.WriteStringWide("abc"); w.Write(7u, 3u); })),
        ["fixed"] = Hex(Bits(w => w.WriteStringFixed("joueur@starhome.local"))),
    };
    var packed = new JsonArray();
    foreach (float f in new[] { 0f, 1f, -1f, 0.5f, 3.14159f, 1000.25f, -65504f, 70000f, 1e-6f, 6.1e-5f, -2.5e-5f })
    {
        byte[] data = Bits(w => w.WritePackedFloat(f));
        using var reader = new GamePacketReader(new MemoryStream(data));
        packed.Add(new JsonObject
        {
            ["value_bits"] = BitConverter.SingleToInt32Bits(f).ToString("X8"),
            ["packed"] = Hex(data),
            ["unpacked_bits"] = BitConverter.SingleToInt32Bits(reader.ReadPackedFloat()).ToString("X8"),
        });
    }
    bits["packed_float"] = packed;
    root["bits"] = bits;
}

// ---------------------------------------------------------------- game frames (auth server)
byte[] Frame(GameMessageOpcode opcode, NexusForever.Network.Message.IWritable message)
{
    byte[] payload = Bits(message.Write);
    using var stream = new MemoryStream();
    using var writer = new GamePacketWriter(stream);
    writer.Write((uint)(ushort)(6 + payload.Length));
    writer.Write(opcode, 16u);
    writer.WriteBytes(payload);
    return stream.ToArray();
}

byte[] EncryptedFrame(PacketCrypt crypt, GameMessageOpcode opcode, NexusForever.Network.Message.IWritable message)
{
    byte[] inner = Bits(w => { w.Write(opcode, 16u); message.Write(w); });
    byte[] encrypted = crypt.Encrypt(inner, inner.Length);
    return Frame(GameMessageOpcode.ServerAuthEncrypted, new ServerAuthEncrypted { Data = encrypted });
}

{
    var authCrypt = new PacketCrypt(PacketCrypt.GetKeyFromAuthBuildAndMessage());
    var frames = new JsonObject
    {
        ["server_hello"] = Hex(Frame(GameMessageOpcode.ServerHello, new ServerHello { AuthVersion = 16042, AuthMessage = 0x97998A0, ConnectionType = 3 })),
        ["auth_denied_plain"] = Hex(Bits(w => { w.Write(GameMessageOpcode.ServerAuthDenied, 16u); new ServerAuthDenied { LoginResult = NpLoginResult.ErrorInvalidToken }.Write(w); })),
        ["auth_denied"] = Hex(EncryptedFrame(authCrypt, GameMessageOpcode.ServerAuthDenied, new ServerAuthDenied { LoginResult = NpLoginResult.ErrorInvalidToken })),
        ["auth_suspended"] = Hex(EncryptedFrame(authCrypt, GameMessageOpcode.ServerAuthDenied, new ServerAuthDenied { LoginResult = NpLoginResult.AccountSuspended, SuspendedDays = 2.5f })),
        ["auth_accepted"] = Hex(EncryptedFrame(authCrypt, GameMessageOpcode.ServerAuthAccepted, new ServerAuthAccepted())),
        ["realm_messages"] = Hex(EncryptedFrame(authCrypt, GameMessageOpcode.ServerRealmMessages, new ServerRealmMessages
        {
            Messages = new List<NetMessage>
            {
                new NetMessage { Index = 0, Messages = new List<string> { "Welcome", "Bienvenue" } },
                new NetMessage { Index = 1, Messages = new List<string> { "Ünïcödé ✦" } },
            }
        })),
        ["realm_messages_empty"] = Hex(EncryptedFrame(authCrypt, GameMessageOpcode.ServerRealmMessages, new ServerRealmMessages())),
        ["realm_info"] = Hex(EncryptedFrame(authCrypt, GameMessageOpcode.ServerRealmInfo, new ServerRealmInfo
        {
            Address = 0x7F000001,
            Port = 24000,
            SessionKey = Pattern(16, 7, 1),
            AccountId = 42,
            RealmName = "StarCore",
            Type = NexusForever.Game.Static.Pregame.RealmType.PVE,
        })),
    };
    root["auth_frames"] = frames;
}

// ---------------------------------------------------------------- ClientHelloAuth as sent by the client
{
    var token = new Guid(Pattern(16, 37, 9));
    byte[] tb = token.ToByteArray();
    var uuid1 = new Guid(Pattern(16, 5, 200));
    byte[] ub = uuid1.ToByteArray();
    void WriteGuid(GamePacketWriter w, byte[] gb)
    {
        w.Write(BitConverter.ToUInt32(gb, 0));
        w.Write(BitConverter.ToUInt16(gb, 4));
        w.Write(BitConverter.ToUInt16(gb, 6));
        w.WriteBytes(gb.Skip(8).ToArray());
    }

    byte[] inner = Bits(w =>
    {
        w.Write(GameMessageOpcode.ClientHelloAuth, 16u);
        w.Write(16042u);
        w.Write(0x1588ul);
        w.WriteStringFixed("Joueur@StarHome.local");
        WriteGuid(w, ub);
        WriteGuid(w, tb);
        w.Write(0x0100007Fu);
        w.Write(3u, 32u);
        w.Write(0u);
        w.Write(0u);
        // hardware
        w.WriteStringWide("GenuineIntel"); w.WriteStringWide("Intel(R) Core(TM)"); w.WriteStringWide("x64 Family 6");
        w.Write(6u); w.Write(1u); w.Write(2u); w.Write(3600u); w.Write(8u);
        w.Write(16384u);
        w.WriteStringWide("NVIDIA GeForce"); w.Write(0x10DEu); w.Write(0x2484u); w.Write(1u); w.Write(0xA1u); w.Write(8192u);
        w.Write(0x10009u); w.Write(0x000A0000u); w.Write(0u); w.Write(1u);
        w.Write(9u);
    });

    var helloAuth = new ClientHelloAuth();
    using (var reader = new GamePacketReader(new MemoryStream(inner)))
    {
        if (reader.ReadUShort() != (ushort)GameMessageOpcode.ClientHelloAuth)
            throw new Exception("opcode");
        helloAuth.Read(reader);
        if (reader.BytesRemaining != 0)
            throw new Exception("ClientHelloAuth not fully read");
    }

    var clientCrypt = new PacketCrypt(PacketCrypt.GetKeyFromAuthBuildAndMessage());
    byte[] encrypted = clientCrypt.Encrypt(inner, inner.Length);
    byte[] frame = Bits(w =>
    {
        w.Write((uint)(4 + 2 + 4 + encrypted.Length));
        w.Write(GameMessageOpcode.ClientEncrypted, 16u);
        w.Write((uint)(encrypted.Length + 4));
        w.WriteBytes(encrypted);
    });

    root["client_hello_auth"] = new JsonObject
    {
        ["inner"] = Hex(inner),
        ["frame"] = Hex(frame),
        ["build"] = helloAuth.Build,
        ["account"] = helloAuth.AccountString,
        ["game_token_hex"] = Convert.ToHexString(helloAuth.GameToken.Guid.ToByteArray()),
        ["game_token_string"] = token.ToString(),
        ["language"] = (int)helloAuth.Language,
        ["realm_data_center"] = helloAuth.RealmDataCenterId,
        ["cpu"] = helloAuth.Hardware.Cpu.Name,
        ["gpu"] = helloAuth.Hardware.Gpu.Name,
    };
}

// ---------------------------------------------------------------- STS replies, as StsSession writes them
string StsReply(uint statusCode, string status, StsWritable message, uint sequence)
{
    var settings = new XmlWriterSettings
    {
        OmitXmlDeclaration = true,
        Indent = true,
        IndentChars = "",
        NewLineChars = "\n",
        Encoding = Encoding.UTF8
    };

    string body;
    using (var stringWriter = new StringWriter())
    using (var writer = XmlWriter.Create(stringWriter, settings))
    {
        writer.WriteStartDocument();
        message.Write(writer);
        writer.WriteEndDocument();
        writer.Flush();
        body = stringWriter.ToString();
    }

    var packet = new ServerStsPacket(statusCode, status, body, sequence, false);
    using var stream = new MemoryStream();
    using (var w = new StreamWriter(stream))
    {
        w.Write(packet.Protocol); w.Write(" "); w.Write(packet.StatusCode); w.Write(" "); w.Write(" "); w.Write(packet.Status); w.Write("\r\n");
        foreach ((string name, string value) in packet.Headers)
        {
            w.Write($"{name}:{value}");
            w.Write("\r\n");
        }
        w.Write("\r\n");
        w.Write(packet.Body);
    }
    return Encoding.UTF8.GetString(stream.ToArray());
}

{
    var tokenGuid = new Guid(Pattern(16, 37, 9));
    root["sts"] = new JsonObject
    {
        ["login_start"] = StsReply(200, "OK", new ServerLoginStartMessage { KeyData = "AAECAw==" }, 2),
        ["key_data"] = StsReply(200, "OK", new ServerKeyDataMessage { KeyData = "BAUGBw==" }, 3),
        ["error"] = StsReply(400, "Bad Request", new ServerErrorMessage(3002), 2),
        ["login_finish"] = StsReply(200, "OK", new ServerLoginFinishMessage { LocationId = "", UserId = "", UserCenter = 0, UserName = "", AccessMask = 1L }, 4),
        ["list_my_accounts"] = StsReply(200, "OK", new ListMyAccountsResponse(), 5),
        ["game_token"] = StsReply(200, "OK", new RequestGameTokenResponse { Token = tokenGuid.ToString() }, 6),
        ["game_token_db_hex"] = Convert.ToHexString(tokenGuid.ToByteArray()),
        ["game_token_string"] = tokenGuid.ToString(),
    };
}

// ---------------------------------------------------------------- world server: up to the character list
{
    var worldHello = new ServerHello { AuthVersion = 16042, RealmId = 1, RealmGroupId = 21, AuthMessage = 0x97998A0, ConnectionType = 11 };
    byte[] helloInner = Bits(w => { w.Write(GameMessageOpcode.ServerHello, 16u); worldHello.Write(w); });
    var buildCrypt = new PacketCrypt(PacketCrypt.GetKeyFromAuthBuildAndMessage());
    byte[] helloEncrypted = buildCrypt.Encrypt(helloInner, helloInner.Length);

    W.Shared.ItemVisual Visual(GS.Entity.ItemSlot slot, ushort display, ushort colour, uint dye)
        => new W.Shared.ItemVisual { Slot = slot, DisplayId = display, ColourSetId = colour, DyeData = dye };

    var first = new W.Pregame.ServerCharacterList.Character
    {
        Id = 0x0102030405060708ul,
        Name = "Étoile",
        Sex = GS.Entity.Sex.Female,
        Race = GS.Entity.Race.Aurin,
        Class = GS.Entity.Class.Esper,
        Faction = 167,
        Level = 50,
        WorldId = 870,
        WorldZoneId = 1234,
        RealmId = 1,
        Path = 3,
        IsLocked = false,
        RequiresRename = true,
        GearMask = 0xFFFFFFFF,
        LastLoggedOutDays = -1.25f,
    };
    first.Appearance.Add(Visual((GS.Entity.ItemSlot)100, 1234, 0, 0));
    first.Appearance.Add(Visual((GS.Entity.ItemSlot)101, 32767, 16383, 0xDEADBEEF));
    first.Gear.Add(Visual((GS.Entity.ItemSlot)1, 4321, 7, 0x12345678));
    first.Location.Yaw = 1.5f;
    first.Location.Pitch = -0.25f;
    first.Labels.Add(1); first.Values.Add(2);
    first.Labels.Add(30); first.Values.Add(40);
    first.Bones.AddRange(new[] { 0.5f, -1f, 0f });
    var second = new W.Pregame.ServerCharacterList.Character { Id = 2, Name = "B", Sex = GS.Entity.Sex.Male, Race = GS.Entity.Race.Human, Class = GS.Entity.Class.Warrior, Faction = 166, Level = 1 };

    var list = new W.Pregame.ServerCharacterList
    {
        ServerTime = 0x01DB4C2A12345678ul,
        RealmId = 1,
        CharacterRemoveIdentity = new W.Shared.Identity { RealmId = 1, Id = 99 },
        CharacterRemoveTime = 5,
        CharacterReservationCount = 6,
        MaxNumberCharacters = 10,
        AdditionalCount = 2,
        FactionRestriction = (GS.Reputation.Faction)166,
        FreeLevel50 = true,
    };
    list.Characters.Add(first);
    list.Characters.Add(second);
    list.EnabledCharacterCreationIds.AddRange(new uint[] { 1, 2 });
    list.DisabledCharacterCreationIds.Add(3);

    var realmList = new W.Pregame.ServerRealmList { Unused = 7 };
    realmList.Realms.Add(new W.Pregame.RealmInfo
    {
        RealmId = 1,
        RealmName = "StarCore",
        RealmNoteStringId = 0,
        Flags = (GS.Pregame.RealmFlag)0,
        Type = GS.Pregame.RealmType.PVP,
        Status = WStatic.RealmStatus.Up,
        Population = WStatic.RealmPopulation.Low,
        AccountRealmInfo = new W.Pregame.RealmInfo.AccountRealmData { RealmId = 1 },
    });
    realmList.Realms.Add(new W.Pregame.RealmInfo
    {
        RealmId = 2,
        RealmName = "Down",
        RealmNoteStringId = 12,
        Flags = (GS.Pregame.RealmFlag)3,
        Type = GS.Pregame.RealmType.PVE,
        Status = WStatic.RealmStatus.Down,
        Population = WStatic.RealmPopulation.Low,
        Unused1 = 9,
        Unused2 = Pattern(16, 3, 1),
        AccountRealmInfo = new W.Pregame.RealmInfo.AccountRealmData { RealmId = 2, CharacterCount = 3, LastPlayedCharacter = "Étoile", LastPlayedTime = 123456789ul },
        Unused3 = 1, Unused4 = 2, Unused5 = 3, Unused6 = 4,
    });
    realmList.Messages.Add(new NetMessage { Index = 0, Messages = new List<string> { "Welcome", "Willkommen" } });

    root["world"] = new JsonObject
    {
        ["server_hello_inner"] = Hex(helloInner),
        ["server_hello_frame"] = Hex(Frame(GameMessageOpcode.ServerRealmEncrypted, new W.ServerRealmEncrypted { Data = helloEncrypted })),
        ["account_currencies"] = Hex(Bits(new W.AccountInventory.ServerAccountCurrencies
        {
            AccountCurrencies = new List<W.AccountInventory.AccountCurrency>
            {
                new() { Type = (GS.AccountInventory.AccountCurrencyType)6, Amount = 1500 },
                new() { Type = (GS.AccountInventory.AccountCurrencyType)11, Amount = 0x0123456789ul },
            }
        }.Write)),
        ["account_currencies_empty"] = Hex(Bits(new W.AccountInventory.ServerAccountCurrencies().Write)),
        ["generic_unlocks"] = Hex(Bits(new W.GenericUnlock.ServerGenericUnlockAccountList { GenericUnlockEntryIds = new List<uint> { 1, 500, 70000 } }.Write)),
        ["entitlements"] = Hex(Bits(new W.AccountInventory.ServerAccountEntitlements
        {
            AccountEntitlements = new List<W.AccountInventory.ServerAccountEntitlements.AccountEntitlement>
            {
                new() { EntitlementId = (GS.Entity.EntitlementType)12, Count = 3 },
                new() { EntitlementId = (GS.Entity.EntitlementType)50, Count = 1 },
            }
        }.Write)),
        ["account_tier"] = Hex(Bits(new W.AccountInventory.ServerAccountTier { Tier = (GS.AccountTier)1 }.Write)),
        ["max_character_level"] = Hex(Bits(new W.Pregame.ServerMaxCharacterLevelAchieved { Level = 50 }.Write)),
        ["character_list"] = Hex(Bits(list.Write)),
        ["character_list_empty"] = Hex(Bits(new W.Pregame.ServerCharacterList { ServerTime = 1, RealmId = 1, MaxNumberCharacters = 12 }.Write)),
        ["realm_list"] = Hex(Bits(realmList.Write)),
    };
}

// ---------------------------------------------------------------- world server: character creation, deletion, selection
{
    // Client messages: NexusForever only reads them, so the bytes are written here in its read order, then read back
    // with its own message classes to prove the layout.
    T ReadClient<T>(byte[] data) where T : IReadable, new()
    {
        var message = new T();
        using var reader = new GamePacketReader(new MemoryStream(data));
        message.Read(reader);
        return message;
    }

    byte[] helloRealm = Bits(w =>
    {
        w.Write(0x1588u);
        w.WriteBytes(Pattern(16, 11, 3));
        w.Write(0x0102030405060708ul);
        w.WriteStringWide("Joueur@StarHome.local");
        w.Write(3u);
    });
    var helloRealmRead = ReadClient<W.Pregame.ClientHelloRealm>(helloRealm);
    if (helloRealmRead.AccountId != 0x1588u || helloRealmRead.AccountString != "Joueur@StarHome.local"
        || !helloRealmRead.SessionKey.SequenceEqual(Pattern(16, 11, 3)) || helloRealmRead.Unused != 0x0102030405060708ul
        || helloRealmRead.Always3 != 3u)
        throw new Exception("ClientHelloRealm");

    byte[] create = Bits(w =>
    {
        w.Write(37u);
        w.WriteStringWide("Étoile Filante");
        w.Write((byte)2, 3u);
        w.Write(3u);
        w.Write(1u); w.Write(3u); w.Write(21u);
        w.Write(5u); w.Write(0u); w.Write(12u);
        w.Write(2u);
        w.Write(0.25f); w.Write(-1.5f);
    });
    var createRead = ReadClient<W.Pregame.ClientCharacterCreate>(create);
    if (createRead.CharacterCreationId != 37u || createRead.Name != "Étoile Filante" || createRead.Path != 2
        || !createRead.Labels.SequenceEqual(new uint[] { 1, 3, 21 }) || !createRead.Values.SequenceEqual(new uint[] { 5, 0, 12 })
        || !createRead.Bones.SequenceEqual(new float[] { 0.25f, -1.5f }))
        throw new Exception("ClientCharacterCreate");

    byte[] delete = Bits(w => w.Write(0x0000000100000002ul));
    if (ReadClient<W.Pregame.ClientCharacterDelete>(delete).CharacterId != 0x0000000100000002ul)
        throw new Exception("ClientCharacterDelete");
    byte[] select = Bits(w => w.Write(42ul));
    if (ReadClient<W.Pregame.ClientCharacterSelect>(select).CharacterId != 42ul)
        throw new Exception("ClientCharacterSelect");

    root["world_characters"] = new JsonObject
    {
        ["client_hello_realm"] = Hex(helloRealm),
        ["client_character_create"] = Hex(create),
        ["client_character_delete"] = Hex(delete),
        ["client_character_select"] = Hex(select),
        ["character_create_ok"] = Hex(Bits(new W.Pregame.ServerCharacterCreate
        {
            CharacterId = 0x0102030405060708ul,
            WorldId = 3460,
            Result = WStatic.CharacterModifyResult.CreateOk,
        }.Write)),
        // Written on 3 bits: 0x0A arrives as 0x02.
        ["character_create_invalid_name"] = Hex(Bits(new W.Pregame.ServerCharacterCreate
        {
            Result = WStatic.CharacterModifyResult.CreateFailed_InvalidName,
        }.Write)),
        ["character_delete_ok"] = Hex(Bits(new W.Pregame.ServerCharacterDeleteResult { Result = WStatic.CharacterModifyResult.DeleteOk }.Write)),
        ["character_delete_failed"] = Hex(Bits(new W.Pregame.ServerCharacterDeleteResult
        {
            Result = WStatic.CharacterModifyResult.DeleteFailed,
            Data = 2,
        }.Write)),
        // 0x39 on 3 bits arrives as 0x01.
        ["character_create_insufficient_funds"] = Hex(Bits(new W.Pregame.ServerCharacterCreate
        {
            Result = WStatic.CharacterModifyResult.CreateFailed_InsufficientFunds,
        }.Write)),
        ["character_select_fail"] = Hex(Bits(new W.Pregame.ServerCharacterSelectFail { Result = WStatic.CharacterSelectResult.Failed }.Write)),
    };
}

// ---------------------------------------------------------------- world server: entering the world, movement, chat
{
    T ReadClient<T>(byte[] data) where T : IReadable, new()
    {
        var message = new T();
        using var reader = new GamePacketReader(new MemoryStream(data));
        message.Read(reader);
        return message;
    }
    WE.NetworkEntityCommand Command(EC id, WE.IEntityCommandModel model) => new() { Command = id, Model = model };
    var v = (float x, float y, float z) => new Vector3(x, y, z);

    // ---- items
    var item = new W.Item.Item
    {
        ItemGuid = 0x0807060504030201ul,
        MakerCharacterId = 17,
        Item2Id = 23456,
        LocationData = new W.Item.ItemLocation { Location = (GS.Entity.InventoryLocation)1, BagIndex = 3 },
        StackCount = 2,
        Charges = 1,
        GlyphData = new W.Item.RuneSlots { Unknown1 = 1, Unknown2 = 2 },
        ThresholdData = new W.Item.ItemThresholds { Unknown1 = 3, Unknown2 = 4 },
        Durability = 0.75f,
        DyeData = 0x11,
        Flags = (GS.Item.ItemFlags)3,
        ReturnTimeRemaining = 4,
        ExpireTimeRemaining = 5,
        UpdateTimeOffset = 6,
        SellPricePrimary = new W.Item.Item.PriceInfo { CostType = 1, Amount = 50, Value = 2 },
        WorldRequirements = new W.Item.WorldRequirements { ItemLevel = 10, Unknown = 3 },
    };
    item.Microchips.Add(7);
    item.Glyphs.Add(8);
    item.Glyphs.Add(9);
    item.TimeLimitedTradingPartnerIdentities.Add(new W.Shared.Identity { RealmId = 1, Id = 2 });
    var inventoryItem = new W.Item.InventoryItem { Item = item, Reason = (WStatic.ItemUpdateReason)0x31 };

    var playerCreate = new W.ServerPlayerCreate
    {
        Xp = 1234,
        RestBonusXp = 55,
        ItemProficiencies = (GS.Entity.ItemProficiency)0x401,
        SpecIndex = 1,
        BonusPower = 2,
        UnknownA0 = 3,
        FactionData = new W.ServerPlayerCreate.Faction
        {
            FactionId = (GS.Reputation.Faction)166,
            FactionReputations = { new() { FactionId = (GS.Reputation.Faction)167, Value = 1.5f } },
        },
        InputKeySet = 1,
        UnknownBC = 8,
        ActiveCostumeIndex = -1,
        UnknownC4 = 9,
        UnknownC8 = 10,
        GearScore = 1.25f,
        IsPvpServer = true,
        MatchingEligibilityFlagMask = 13,
        CharacterEntitlements = { new() { Entitlement = (GS.Entity.EntitlementType)14, Count = 15 } },
    };
    playerCreate.Inventory.Add(inventoryItem);
    playerCreate.Money[0] = 100;
    playerCreate.Money[15] = 7;
    playerCreate.Pets.Add(new W.ServerPlayerCreate.Pet { Guid = 4, SummoningSpell = 5, ValidStances = 6, Stance = 7 });
    playerCreate.KnownDyes.Add(11);
    playerCreate.KnownDyes.Add(12);
    playerCreate.TradeskillMaterials[0] = 3;
    playerCreate.TradeskillMaterials[511] = 4;

    // ---- entity creation
    var playerModel = new WE.Model.PlayerEntityModel
    {
        Id = 0x0102030405060708ul,
        RealmId = 1,
        Name = "Étoile",
        Race = (GS.Entity.Race)1,
        Class = (GS.Entity.Class)2,
        Sex = (GS.Entity.Sex)1,
        Bones = new List<float> { 0.5f, -1f },
        Title = 5,
    };
    var entityCreate = new W.ServerEntityCreate
    {
        Guid = 77,
        Type = GS.Entity.EntityType.Player,
        EntityModel = playerModel,
        Stats =
        {
            new W.Shared.StatValueInitial { Stat = (GS.Entity.Stat)0, Type = GS.Entity.StatType.Integer, Value = 800 },
            new W.Shared.StatValueInitial { Stat = (GS.Entity.Stat)12, Type = GS.Entity.StatType.Data, Value = 5, Data = 6 },
            new W.Shared.StatValueInitial { Stat = (GS.Entity.Stat)20, Type = GS.Entity.StatType.Float, Value = 1.5f },
        },
        Time = 0x1000,
        Commands =
        {
            Command(EC.SetPlatform, new WEC.SetPlatformCommand { UnitId = 0 }),
            Command(EC.SetPosition, new WEC.SetPositionCommand { Position = v(1, 2, 3) }),
            Command(EC.SetVelocityDefaults, new WEC.SetVelocityDefaultsCommand()),
            Command(EC.SetMoveDefaults, new WEC.SetMoveDefaultsCommand()),
            Command(EC.SetRotation, new WEC.SetRotationCommand { Rotation = v(0.5f, 0, 0) }),
            Command(EC.SetScale, new WEC.SetScaleCommand { Scale = 1f }),
            Command(EC.SetStateDefault, new WEC.SetStateDefaultCommand()),
            Command(EC.SetModeDefault, new WEC.SetModeDefaultCommand()),
        },
        Properties = { new W.Shared.PropertyValue { Property = (GS.Entity.Property)0, BaseValue = 1.5f, Value = 2.5f } },
        VisibleItems = { new W.Shared.ItemVisual { Slot = (GS.Entity.ItemSlot)1, DisplayId = 2, ColourSetId = 3, DyeData = 4 } },
        Faction1 = (GS.Reputation.Faction)166,
        Faction2 = (GS.Reputation.Faction)167,
        UnitTagOwner = 5,
        GroupTagOwner = 6,
        UnknownA8 = new W.ServerEntityCreate.UnknownStructureA8 { Type = 1, Unknown1 = 0x1FFFF },
        WorldPlacementData = new W.ServerEntityCreate.WorldPlacement { Type = 0, Unknown0 = true },
        UnknownC8 = new W.ServerEntityCreate.UnknownStructureC8 { Type = 3 },
        MiniMapMarker = 7,
        DisplayInfo = 8,
        OutfitInfo = 9,
    };

    // ---- world entities: a creature as NexusForever spawns it from the world database, and every model it uses
    var creatureCreate = new W.ServerEntityCreate
    {
        Guid = 4242,
        Type = GS.Entity.EntityType.NonPlayer,
        EntityModel = new WE.Model.NonPlayerEntityModel { CreatureId = 0x3FFFF, QuestChecklistIdx = 6 },
        CreateFlags = (GS.Entity.EntityCreateFlag)4,
        Stats =
        {
            new W.Shared.StatValueInitial { Stat = (GS.Entity.Stat)0, Type = GS.Entity.StatType.Integer, Value = 2372 },
            new W.Shared.StatValueInitial { Stat = (GS.Entity.Stat)10, Type = GS.Entity.StatType.Integer, Value = 8 },
            new W.Shared.StatValueInitial { Stat = (GS.Entity.Stat)12, Type = GS.Entity.StatType.Data, Value = 3, Data = 0 },
        },
        Time = 12,
        Commands =
        {
            Command(EC.SetPlatform, new WEC.SetPlatformCommand { UnitId = 0 }),
            Command(EC.SetPosition, new WEC.SetPositionCommand { Position = v(4174.411f, -1044.904f, -3997.365f) }),
            Command(EC.SetVelocityDefaults, new WEC.SetVelocityDefaultsCommand()),
            Command(EC.SetMoveDefaults, new WEC.SetMoveDefaultsCommand()),
            Command(EC.SetRotation, new WEC.SetRotationCommand { Rotation = v(-1.416983f, 0, 0) }),
            Command(EC.SetScale, new WEC.SetScaleCommand { Scale = 1f }),
            Command(EC.SetStateDefault, new WEC.SetStateDefaultCommand()),
            Command(EC.SetModeDefault, new WEC.SetModeDefaultCommand()),
        },
        Properties = { new W.Shared.PropertyValue { Property = (GS.Entity.Property)7, BaseValue = 2372f, Value = 2372f } },
        Faction1 = (GS.Reputation.Faction)171,
        Faction2 = (GS.Reputation.Faction)171,
        WorldPlacementData = new W.ServerEntityCreate.WorldPlacement { Type = 1, ActivePropId = 0x0102030405060708ul, SocketId = 0x3FFF },
        DisplayInfo = 22283,
        OutfitInfo = 9032,
    };
    // Each model as ServerEntityCreate writes it: the 6-bit type, then the model.
    string ModelBits(GS.Entity.EntityType type, WE.IEntityModel model) => Hex(Bits(w => { w.Write(type, 6u); model.Write(w); }));
    var entityModels = new JsonObject
    {
        ["non_player"] = ModelBits(GS.Entity.EntityType.NonPlayer, new WE.Model.NonPlayerEntityModel { CreatureId = 312, QuestChecklistIdx = 1 }),
        ["collectable_unit"] = ModelBits(GS.Entity.EntityType.CollectableUnit, new WE.Model.CollectableUnitEntityModel { CreatureId = 2, QuestChecklistIdx = 3 }),
        ["simple"] = ModelBits(GS.Entity.EntityType.Simple, new WE.Model.SimpleEntityModel { CreatureId = 4, QuestChecklistIdx = 5 }),
        ["platform"] = ModelBits(GS.Entity.EntityType.Platform, new WE.Model.PlatformEntityModel { CreatureId = 6, QuestChecklistIdx = 7 }),
        ["ai_turret"] = ModelBits(GS.Entity.EntityType.AiTurret, new WE.Model.AiTurretEntityModel { CreatureId = 8, QuestChecklistIdx = 9 }),
        ["simple_collidable"] = ModelBits(GS.Entity.EntityType.SimpleCollidable, new WE.Model.SimpleCollidableEntityModel { CreatureId = 10, QuestChecklistIdx = 11 }),
        ["destructible"] = ModelBits(GS.Entity.EntityType.Destructible, new WE.Model.DestructibleEntityModel { CreatureId = 12 }),
        ["door"] = ModelBits(GS.Entity.EntityType.Door, new WE.Model.DoorEntityModel { CreatureId = 13 }),
        ["harvest_unit"] = ModelBits(GS.Entity.EntityType.HarvestUnit, new WE.Model.HarvestUnitEntityModel { CreatureId = 14 }),
        ["mail_box"] = ModelBits(GS.Entity.EntityType.MailBox, new WE.Model.MailboxEntityModel { CreatureId = 15 }),
        ["bind_point"] = ModelBits(GS.Entity.EntityType.BindPoint, new WE.Model.BindpointEntityModel { CreatureId = 0x3FFFF }),
        ["instance_portal"] = ModelBits(GS.Entity.EntityType.InstancePortal, new WE.Model.InstancePortalEntityModel { CreatureId = 17, RemainingTimeMs = 60000 }),
    };

    // ---- movement: the commands a client sends, in NexusForever's read order, then relayed as NexusForever does
    // NexusForever's singletons resolve through its legacy service provider.
    var legacyServices = new ServiceCollection();
    legacyServices.AddSingleton<WE.EntityCommandManager>();
    NexusForever.Shared.LegacyServiceProvider.Provider = legacyServices.BuildServiceProvider();
    WE.EntityCommandManager.Instance.Initialise();
    byte[] clientCommands = Bits(w =>
    {
        w.Write(99u);
        w.Write(15u);
        w.Write(0u, 5u); w.Write(1234u);
        w.Write(2u, 5u); w.WriteVector3(v(10.5f, 20.25f, -30f)); w.Write(true);
        w.Write(8u, 5u); w.WritePackedVector3(v(1f, 0.5f, -2f)); w.Write(false);
        w.Write(11u, 5u); w.WritePackedVector3(v(0f, 0f, 1f)); w.Write(false);
        w.Write(14u, 5u); w.WriteVector3(v(0.5f, 0f, 0f)); w.Write(true);
        w.Write(24u, 5u); w.Write(0x41u);
        w.Write(27u, 5u); w.Write(2u);
        w.Write(1u, 5u); w.Write(0u);
        w.Write(6u, 5u); w.Write(1u, 10u); w.Write(77u); w.WritePackedFloat(2f); w.Write(7u); w.Write(8u); w.Write(9u);
        w.WritePackedVector3(v(1f, 1f, 1f)); w.Write(3u, 4u); w.Write(10u); w.Write(11u); w.Write(true); w.Write(false);
        w.Write(7u, 5u); w.WriteVector3(v(1, 2, 3)); w.WriteVector3(v(4, 5, 6)); w.Write(12u); w.Write(13u); w.Write(14u); w.Write(true);
        w.Write(16u, 5u); w.Write(15u); w.Write((ushort)16); w.Write(17u); w.Write(5u, 4u); w.Write(18u); w.Write(false); w.Write(true);
        w.Write(17u, 5u); w.Write(2u, 10u); w.Write(19u); w.Write(20u); w.WritePackedFloat(0.5f); w.Write(21u); w.Write(22u); w.Write(23u);
        w.Write(6u, 4u); w.Write(24u); w.Write(25u); w.Write(true);
        w.Write(3u, 5u); w.Write(1u, 10u); w.Write(26u); w.WriteVector3(v(7, 8, 9)); w.Write(1u, 2u); w.Write(27u); w.Write(false);
        w.Write(23u, 5u); w.Write(2u, 8u); w.Write(28u); w.Write(29u); w.WritePackedFloat(1f); w.WritePackedFloat(2f); w.Write(2u, 2u); w.Write(30u); w.Write(true);
        w.Write(28u, 5u); w.Write(1u, 8u); w.Write(31u); w.Write(1u); w.Write(32u);
    });
    var clientCommandsRead = ReadClient<W.ClientEntityCommand>(clientCommands);
    if (clientCommandsRead.Time != 99u || clientCommandsRead.Commands.Count != 15)
        throw new Exception("ClientEntityCommand");
    var relayed = new W.ServerEntityCommand { Guid = 77, Time = 99, TimeReset = true, Commands = clientCommandsRead.Commands.ToList() };
    var serverOnly = new W.ServerEntityCommand
    {
        Guid = 78,
        Time = 100,
        ServerControlled = true,
        Commands =
        {
            Command(EC.SetPositionPath, new WEC.SetPositionPathCommand { Positions = { v(1, 2, 3), v(4, 5, 6) }, Speed = 2f, Type = (GS.Entity.Movement.Spline.SplineType)1, Mode = (GS.Entity.Movement.Spline.SplineMode)2, Offset = 3, Blend = true }),
            Command(EC.SetPositionSpline, new WEC.SetPositionSplineCommand { SplineId = 4, Speed = 5.5f, Position = 6.25f, FormationData = v(1, 0, -1), Mode = (GS.Entity.Movement.Spline.SplineMode)3, Offset = 7, Blend = true, IsContinuing = false, AdjustSpeedToLength = true }),
            Command(EC.SetVelocityKeys, new WEC.SetVelocityKeysCommand { Times = { 1, 2 }, Velocities = { v(1, 1, 1), v(2, 2, 2) }, Type = 1, Offset = 8, Blend = false }),
            Command(EC.SetVelocityDefaults, new WEC.SetVelocityDefaultsCommand { Blend = true }),
            Command(EC.SetMoveKeys, new WEC.SetMoveKeysCommand { Times = { 3 }, Moves = { v(0, 0, 1) }, Type = 2, Offset = 9, Blend = true }),
            Command(EC.SetMoveDefaults, new WEC.SetMoveDefaultsCommand { Blend = false }),
            Command(EC.SetRotationKeys, new WEC.SetRotationKeysCommand { Times = { 4 }, Rotations = { v(0.5f, 0, 0) }, Type = 3, Offset = 10, Blend = false }),
            Command(EC.SetRotationFaceUnit, new WEC.SetRotationFaceUnitCommand { UnitId = 11, Blend = true }),
            Command(EC.SetRotationFacePosition, new WEC.SetRotationFacePositionCommand { Position = v(12, 13, 14), Blend = false }),
            Command(EC.SetRotationSpin, new WEC.SetRotationSpinCommand { Rotation = v(0, 1, 0), FlightTime = 15, Spin = 0.5f, Offset = 16, Blend = true }),
            Command(EC.SetRotationDefaults, new WEC.SetRotationDefaultsCommand { Blend = true }),
            Command(EC.SetScale, new WEC.SetScaleCommand { Scale = 1.5f, Blend = false }),
            Command(EC.SetStateKeys, new WEC.SetStateKeysCommand { Times = { 17, 18 }, States = { (GS.Entity.Movement.Command.State.StateFlags)1, (GS.Entity.Movement.Command.State.StateFlags)0x40 }, Offset = 19 }),
            Command(EC.SetStateDefault, new WEC.SetStateDefaultCommand { Strafe = true }),
            Command(EC.SetModeDefault, new WEC.SetModeDefaultCommand { Unused = false }),
        },
    };

    // ---- chat
    var chatServices = new ServiceCollection();
    chatServices.AddNetworkWorldChat();
    var chatProvider = chatServices.BuildServiceProvider();
    byte[] clientChat = Bits(w =>
    {
        w.Write(4u, 14u); w.Write(0ul);
        w.WriteStringWide("Bonjour à tous");
        w.Write(3u, 5u);
        w.Write(1u, 4u); w.Write((ushort)0); w.Write((ushort)3); w.Write(0x1234u, 14u);
        w.Write(10u, 4u); w.Write((ushort)4); w.Write((ushort)7); w.Write(7u, 14u); w.Write(1.5f); w.Write(-2f);
        w.Write(8u, 4u); w.Write((ushort)8); w.Write((ushort)9);
        w.Write(9ul); w.Write(100u, 18u); w.Write(10ul); w.Write(11ul); w.Write(12u); w.Write(13ul); w.Write(14u); w.Write(15u);
        w.Write((byte)16); w.Write(17u, 18u); w.Write(1u, 3u); w.Write(0.5f); w.Write(2u, 4u); w.Write(18u); w.Write(19u);
        w.Write((ushort)12);
    });
    var clientChatRead = new W.Chat.ClientChat(chatProvider);
    using (var reader = new GamePacketReader(new MemoryStream(clientChat)))
        clientChatRead.Read(reader);
    if (clientChatRead.Message != "Bonjour à tous" || clientChatRead.Formats.Count != 3 || clientChatRead.ChatMessageId != 12
        || ((WChat.ChatFormatAlien)clientChatRead.Formats[0].Model).RandomTextSeed != 0x1234u
        || ((WChat.ChatFormatItemFull)clientChatRead.Formats[2].Model).RuneSlotItem2Ids[1] != 19u)
        throw new Exception("ClientChat");
    W.Chat.ChatFormat Format(GS.Chat.ChatFormatType type, ushort start, ushort stop, IChatFormatModel model)
        => new() { Type = type, StartIndex = start, StopIndex = stop, Model = model };
    var serverChat = new W.Chat.ServerChat
    {
        Channel = new W.Chat.Channel { ChatChannelId = (GS.Chat.ChatChannelType)4 },
        GM = true,
        From = new W.Shared.Identity(),
        FromName = "Étoile",
        Text = "Salut",
        Formats =
        {
            Format(GS.Chat.ChatFormatType.Format0, 0, 1, new WChat.ChatFormat0 { Unknown = true }),
            Format(GS.Chat.ChatFormatType.Alien, 1, 2, new WChat.ChatFormatAlien { RandomTextSeed = 0x12345 }),
            Format(GS.Chat.ChatFormatType.Roleplay, 2, 3, new WChat.ChatFormatRoleplay { Unknown = false }),
            Format(GS.Chat.ChatFormatType.Format3, 3, 4, new WChat.ChatFormat3 { Unknown = true }),
            Format(GS.Chat.ChatFormatType.ItemId, 4, 5, new WChat.ChatFormatItemId { Item2Id = 12345 }),
            Format(GS.Chat.ChatFormatType.QuestId, 5, 6, new WChat.ChatFormatQuestId { Quest2Id = 6789 }),
            Format(GS.Chat.ChatFormatType.ArchiveArticle, 6, 7, new WChat.ChatFormatArchiveArticle { ArchiveArticleId = 321 }),
            Format(GS.Chat.ChatFormatType.Profanity, 7, 8, new WChat.ChatFormatProfanity { RandomTextSeed = 0xABCDE }),
            Format(GS.Chat.ChatFormatType.ItemFull, 8, 9, new WChat.ChatFormatItemFull { ItemGuid = 1, Item2Id = 2, ChargeAmounts = { 0.5f }, RuneSlotItem2Ids = { 3, 4 } }),
            Format(GS.Chat.ChatFormatType.ItemGuid, 9, 10, new WChat.ChatFormatItemGuid { ItemGuid = 0x1122334455667788ul }),
            Format(GS.Chat.ChatFormatType.NavPoint, 10, 11, new WChat.ChatFormatNavPoint { MapZoneId = 7, X = 1.5f, Y = -2f }),
            Format(GS.Chat.ChatFormatType.Loot, 11, 12, new WChat.ChatFormatLoot { LootUnitId = 99 }),
        },
        UnitId = 77,
        PremiumTier = 1,
    };
    var chatAccept = new W.Chat.ServerChatAccept { ChatMessageId = 12, SenderName = "Étoile", RealmName = "StarCore", UnitId = 77 };
    chatAccept.Formats.Add(new WChat.ChatFormatItemFull { ItemGuid = 5, Item2Id = 6 });

    // ---- bit arrays
    var flair = new NetworkBitArray(512, NetworkBitArray.BitOrder.MostSignificantBit);
    flair.SetBit(0, true);
    flair.SetBit(9, true);
    var zoneBits = new NetworkBitArray(18, NetworkBitArray.BitOrder.LeastSignificantBit);
    zoneBits.SetBit(1, true);
    var queues = new NetworkBitArray(16, NetworkBitArray.BitOrder.LeastSignificantBit);
    queues.SetBit(2, true);
    var currencies = new ulong[15];
    currencies[0] = 3;
    var accountCurrencies = new ulong[19];
    accountCurrencies[18] = 4;

    root["world_entry"] = new JsonObject
    {
        ["change_world"] = Hex(Bits(new W.ServerChangeWorld { WorldId = 870, Position = new WE.Position(v(1.5f, -2.25f, 300.125f)), Yaw = 0.5f, Pitch = -0.25f }.Write)),
        ["character_flags"] = Hex(Bits(new W.ServerCharacterFlagsUpdated { Flags = (GS.Entity.CharacterFlag)0x00010002 }.Write)),
        ["time_of_day"] = Hex(Bits(new W.Info.ServerTimeOfDay { TimeOfDay = 3600, Season = 2, LengthOfDay = 12600 }.Write)),
        ["path_initialise"] = Hex(Bits(new W.PlayerPath.ServerPathInitialise
        {
            ActivePath = (GS.PlayerPath.Path)2,
            PathProgress = new uint[] { 1, 2, 3, 4 },
            PathUnlockedMask = (GS.PlayerPath.PathUnlockedMask)5,
            TimeSinceLastActivateInDays = -1.5f,
        }.Write)),
        ["housing_basics"] = Hex(Bits(new W.Housing.ServerHousingBasics
        {
            ResidenceId = 0x0102030405060708ul,
            NeighbourhoodId = 9,
            PrivacyLevel = (W.Housing.ServerHousingBasics.ResidencePrivacyLevelFlags)2,
        }.Write)),
        ["housing_neighbours"] = Hex(Bits(new W.Housing.ServerHousingNeighbours().Write)),
        ["instance_settings"] = Hex(Bits(new W.ServerInstanceSettings
        {
            Difficulty = (GS.Setting.WorldDifficulty)1,
            PrimeLevel = 3,
            Flags = (W.ServerInstanceSettings.WorldSetting)5,
            ClientEntitySendUpdateInterval = 125,
        }.Write)),
        ["movement_control"] = Hex(Bits(new W.ServerMovementControl { Ticket = 1, Immediate = true, UnitId = 0x1234 }.Write)),
        ["costume_list"] = Hex(Bits(new W.Costume.ServerCostumeList().Write)),
        ["costume_item_list"] = Hex(Bits(new W.Costume.ServerCostumeItemList { Item2Ids = { 5, 0x20000 } }.Write)),
        ["player_create"] = Hex(Bits(playerCreate.Write)),
        ["titles"] = Hex(Bits(new W.ServerTitles { Titles = { new() { TitleId = 77, InSchedule = true, TimeRemaining = 99 } } }.Write)),
        ["item_add"] = Hex(Bits(new W.Item.ServerItemAdd { InventoryItem = inventoryItem }.Write)),
        ["abilities"] = Hex(Bits(new W.Abilities.ServerAbilities
        {
            Spells = { new() { Spell4BaseId = 23148, TierIndexAchieved = 1 }, new() { Spell4BaseId = 1234, TierIndexAchieved = 2, SpecIndex = 3 } },
        }.Write)),
        ["ability_points"] = Hex(Bits(new W.Abilities.ServerAbilityPoints { AbilityPoints = 42, TotalAbilityPoints = 42 }.Write)),
        ["action_set"] = Hex(Bits(new W.Abilities.ServerActionSet
        {
            Unlocked = 1,
            Result = WStatic.LimitedActionSetResult.Ok,
            Actions =
            {
                new() { ShortcutType = (GS.Spell.ShortcutType)4, Location = new W.Item.ItemLocation { Location = (GS.Entity.InventoryLocation)300 }, ObjectId = 23148 },
                new() { ShortcutType = (GS.Spell.ShortcutType)0, Location = new W.Item.ItemLocation { Location = (GS.Entity.InventoryLocation)300, BagIndex = 1 } },
            },
        }.Write)),
        ["amp_list"] = Hex(Bits(new W.Abilities.ServerAmpList { SpecIndex = 2, Amps = { 3, 4 } }.Write)),
        ["cooldown_list"] = Hex(Bits(new W.Spell.ServerCooldownList().Write)),
        ["pet_customisation_list"] = Hex(Bits(new W.Pet.ServerPetCustomisationList { UnlockedFlair = flair }.Write)),
        ["datacube_update_list"] = Hex(Bits(new W.ServerDatacubeUpdateList().Write)),
        ["mail_available"] = Hex(Bits(new W.Mail.ServerMailAvailable().Write)),
        ["zone_map"] = Hex(Bits(new W.Map.ServerZoneMap { ZoneMapId = 5, Count = 18, ZoneMapBits = zoneBits }.Write)),
        ["account_currency_grant"] = Hex(Bits(new W.AccountInventory.ServerAccountCurrencyGrant
        {
            AccountCurrency = new W.AccountInventory.AccountCurrency { Type = (GS.AccountInventory.AccountCurrencyType)6, Amount = 7 },
            NewAmount = 8,
            SignatureBonusAmount = 9,
            EssenceBonusAmount = 10,
        }.Write)),
        ["quest_init"] = Hex(Bits(new W.ServerQuestInit { DailyRandomSeed = 0x1122334455667788ul }.Write)),
        ["achievement_init"] = Hex(Bits(new W.Achievement.ServerAchievementInit().Write)),
        ["premium_rewards"] = Hex(Bits(new W.Reward.ServerPremiumRewards
        {
            Properties =
            {
                new()
                {
                    RewardPropertyId = (GS.Reward.RewardPropertyType)3,
                    Data = 4,
                    ModifierType = GS.Reward.RewardModifierValueType.Discrete,
                    Value = 5,
                    OwnerMultipliers =
                    {
                        new() { OwnerType = (GS.Reward.RewardModifierOwner)1, OwnerId = 2, ModifierType = GS.Reward.RewardModifierValueType.MultiplicativeScalar, Value = 1.5f },
                    },
                },
                new() { RewardPropertyId = (GS.Reward.RewardPropertyType)6, ModifierType = GS.Reward.RewardModifierValueType.AdditiveScalar, Value = 0.25f },
            },
        }.Write)),
        ["resurrection_state"] = Hex(Bits(new W.ServerResurrectionState { Forbidden = true, RezType = (GS.Entity.ResurrectionType)1 }.Write)),
        ["stance_changed"] = Hex(Bits(new W.Abilities.ServerStanceChanged { InnateIndex = 2 }.Write)),
        ["phase_visibility"] = Hex(Bits(new W.ServerPhaseVisibilityWorldLocation { PhasesThatPerceiveMe = 1, PhasesIPerceive = 1 }.Write)),
        ["guild_init"] = Hex(Bits(new W.Guild.ServerGuildInit { ShowNameplateIndex = 3 }.Write)),
        ["matching_queue_status"] = Hex(Bits(new W.ServerMatchingQueueStatus
        {
            Status = (GS.Matching.MatchingQueueStatus)1,
            JoinedMatchType = (GS.Matching.MatchType)3,
            ReadyMatchType = (GS.Matching.MatchType)4,
            QueuesJoined = queues,
        }.Write)),
        ["player_entered_world"] = Hex(Bits(new W.ServerPlayerEnteredWorld().Write)),
        ["client_entered_world"] = Hex(Bits(w => w.Write(1234u, 15u))),
        ["logout_update"] = Hex(Bits(new W.ServerLogoutUpdate
        {
            TimeTillLogout = 30000,
            SignatureBonusData = new W.ServerLogoutUpdate.SignatureBonuses { Xp = 1, ElderPoints = 2, Currencies = currencies, AccountCurrencies = accountCurrencies },
        }.Write)),
        ["logout"] = Hex(Bits(new W.ServerLogout { Requested = true, Reason = (W.LogoutReason)19 }.Write)),
        ["client_logout_request"] = Hex(Bits(w => w.Write(true))),
        ["entity_destroy"] = Hex(Bits(new W.ServerEntityDestroy { Guid = 77, Unknown0 = true }.Write)),
        ["player_changed"] = Hex(Bits(new W.ServerPlayerChanged { Guid = 77, Unknown1 = 1 }.Write)),
        ["set_unit_path_type"] = Hex(Bits(new W.ServerSetUnitPathType { UnitId = 77, Path = (GS.PlayerPath.Path)3 }.Write)),
        ["entity_create"] = Hex(Bits(entityCreate.Write)),
        ["creature_create"] = Hex(Bits(creatureCreate.Write)),
        ["entity_models"] = entityModels,
        ["client_entity_command"] = Hex(clientCommands),
        ["entity_command_relayed"] = Hex(Bits(relayed.Write)),
        ["entity_command_server"] = Hex(Bits(serverOnly.Write)),
        ["client_chat"] = Hex(clientChat),
        ["chat"] = Hex(Bits(serverChat.Write)),
        ["chat_accept"] = Hex(Bits(chatAccept.Write)),
        ["chat_result"] = Hex(Bits(new W.Chat.ServerChatResult
        {
            Channel = new W.Chat.Channel { ChatChannelId = (GS.Chat.ChatChannelType)4 },
            ChatResult = (GS.Chat.ChatResult)17,
            ChatMessageId = 12,
        }.Write)),
    };
    if (ReadClient<W.ClientEnteredWorld>(Bits(w => w.Write(1234u, 15u))).WorldZoneId != 1234)
        throw new Exception("ClientEnteredWorld");
    if (!ReadClient<W.ClientLogoutRequest>(Bits(w => w.Write(true))).Initiated)
        throw new Exception("ClientLogoutRequest");
}

// ---------------------------------------------------------------- world server: inventory and items
{
    T ReadClient<T>(byte[] data) where T : IReadable, new()
    {
        var message = new T();
        using var reader = new GamePacketReader(new MemoryStream(data));
        message.Read(reader);
        return message;
    }
    // `ItemLocation` as the client writes it: 9-bit location, 32-bit bag index.
    void Location(GamePacketWriter w, uint location, uint bagIndex) { w.Write(location, 9u); w.Write(bagIndex); }
    W.Item.ItemDragDrop DragDrop(ulong guid, uint location, byte bagSlot) => new()
    {
        ItemGuid = guid,
        DragDrop = new W.Item.InventoryId { Location = (GS.Entity.InventoryLocation)location, BagSlot = bagSlot },
    };

    byte[] clientMove = Bits(w => { Location(w, 0, 16); Location(w, 1, 300); });
    var moveRead = ReadClient<W.Item.ClientItemMove>(clientMove);
    if ((uint)moveRead.From.Location != 0 || moveRead.From.BagIndex != 16 || (uint)moveRead.To.Location != 1 || moveRead.To.BagIndex != 300)
        throw new Exception("ClientItemMove");
    byte[] clientSplit = Bits(w => { w.Write(0x0102030405060708ul); Location(w, 1, 7); w.Write(5u); });
    var splitRead = ReadClient<W.Item.ClientItemSplit>(clientSplit);
    if (splitRead.ItemGuid != 0x0102030405060708ul || (uint)splitRead.Location.Location != 1 || splitRead.Location.BagIndex != 7 || splitRead.Count != 5)
        throw new Exception("ClientItemSplit");
    byte[] clientDelete = Bits(w => Location(w, 2, 31));
    var deleteRead = ReadClient<W.Item.ClientItemDelete>(clientDelete);
    if ((uint)deleteRead.From.Location != 2 || deleteRead.From.BagIndex != 31)
        throw new Exception("ClientItemDelete");

    root["world_items"] = new JsonObject
    {
        ["client_item_move"] = Hex(clientMove),
        ["client_item_split"] = Hex(clientSplit),
        ["client_item_delete"] = Hex(clientDelete),
        ["item_move"] = Hex(Bits(new W.Item.ServerItemMove { To = DragDrop(0x1122334455667788ul, 1, 15) }.Write)),
        ["item_swap"] = Hex(Bits(new W.Item.ServerItemSwap { To = DragDrop(41, 0, 16), From = DragDrop(42, 1, 3) }.Write)),
        // `Inventory.ItemLocationToDragDropData` for an item no longer in a bag (`InventoryLocation.None`).
        ["item_swap_deleted"] = Hex(Bits(new W.Item.ServerItemSwap { To = DragDrop(41, ushort.MaxValue, 0), From = DragDrop(42, 1, 3) }.Write)),
        ["item_delete"] = Hex(Bits(new W.Item.ServerItemDelete { ItemGuid = 43, Reason = WStatic.ItemUpdateReason.Loot }.Write)),
        ["item_stack_count_update"] = Hex(Bits(new W.Item.ServerItemStackCountUpdate { ItemGuid = 44, StackCount = 17, Reason = WStatic.ItemUpdateReason.NoReason }.Write)),
        ["item_error"] = Hex(Bits(new W.Item.ServerItemError { ItemGuid = 45, ErrorCode = WStatic.GenericError.ItemNotValidForSlot }.Write)),
        ["entity_visual_update"] = Hex(Bits(new W.ServerEntityVisualUpdate
        {
            UnitId = 77,
            Race = 4,
            Sex = 1,
            ItemVisuals =
            {
                new W.Shared.ItemVisual { Slot = GS.Entity.ItemSlot.ArmorChest, DisplayId = 0x7FFF, ColourSetId = 3, DyeData = 4 },
                new W.Shared.ItemVisual { Slot = GS.Entity.ItemSlot.WeaponPrimary, DisplayId = 1234 },
            },
        }.Write)),
        ["entity_properties_update"] = Hex(Bits(new W.ServerEntityPropertiesUpdate
        {
            UnitId = 77,
            Properties =
            {
                new W.Shared.PropertyValue { Property = (GS.Entity.Property)7, BaseValue = 200f, Value = 263.5f },
                new W.Shared.PropertyValue { Property = (GS.Entity.Property)42, BaseValue = 0f, Value = 12.25f },
            },
        }.Write)),
        ["entity_health_update"] = Hex(Bits(new W.ServerEntityHealthUpdate { UnitId = 77, Health = 263 }.Write)),
        ["entity_stat_update_integer"] = Hex(Bits(new W.ServerEntityStatUpdateInteger
        {
            UnitId = 77,
            Stat = new W.Shared.StatValueUpdate { Stat = GS.Entity.Stat.Shield, Type = GS.Entity.StatType.Integer, Value = 450f },
        }.Write)),
    };
}

// ---------------------------------------------------------------- world server: spells and combat
{
    T ReadClient<T>(byte[] data) where T : IReadable, new()
    {
        var message = new T();
        using var reader = new GamePacketReader(new MemoryStream(data));
        message.Read(reader);
        return message;
    }
    WE.Position At(float x, float y, float z) => new(new Vector3(x, y, z));

    byte[] clientCast = Bits(w => { w.Write(0x01020304u); w.Write((ushort)7); w.Write(0x0A0B0C0Du); w.Write(true); });
    var castRead = ReadClient<W.Spell.ClientCastSpell>(clientCast);
    if (castRead.ClientSpellCastUniqueId != 0x01020304u || castRead.BagIndex != 7 || castRead.TargetUnitId != 0x0A0B0C0Du || !castRead.ButtonPressed)
        throw new Exception("ClientCastSpell");
    byte[] clientContinuous = Bits(w => { w.Write((ushort)3); w.Write(99u); w.Write(false); });
    var continuousRead = ReadClient<W.Spell.ClientCastSpellContinuous>(clientContinuous);
    if (continuousRead.BagIndex != 3 || continuousRead.TargetUnitId != 99u || continuousRead.ButtonPressed)
        throw new Exception("ClientCastSpellContinuous");
    byte[] clientStop = Bits(w => { w.Write(77u); w.Write(GS.Spell.CastResult.SpellCancelled, 9u); w.Write(true); });
    var stopRead = ReadClient<W.Spell.ClientSpellStopCast>(clientStop);
    if (stopRead.ServerUniqueId != 77u || stopRead.CastResult != GS.Spell.CastResult.SpellCancelled || !stopRead.Cancelled)
        throw new Exception("ClientSpellStopCast");
    byte[] clientSelect = Bits(w => w.Write(0x00C0FFEEu));
    if (ReadClient<W.ClientEntitySelect>(clientSelect).Guid != 0x00C0FFEEu)
        throw new Exception("ClientEntitySelect");

    root["world_spells"] = new JsonObject
    {
        ["client_cast_spell"] = Hex(clientCast),
        ["client_cast_spell_continuous"] = Hex(clientContinuous),
        ["client_spell_stop_cast"] = Hex(clientStop),
        ["client_entity_select"] = Hex(clientSelect),
        ["spell_start"] = Hex(Bits(new W.Spell.ServerSpellStart
        {
            ServerUniqueId = 12,
            Spell4Id = 0x2ABCD,
            RootSpell4Id = 3,
            ParentSpell4Id = 0x3FFFF,
            CasterId = 4001,
            PrimaryTargetId = 4001,
            FieldPosition = At(1.5f, -2.25f, 3000.125f),
            Yaw = 0.75f,
            UserInitiatedSpellCast = true,
            InitialPositionData = { new W.Spell.ServerSpellStart.InitialPosition { UnitId = 4001, TargetFlags = 3, Position = At(1.5f, -2.25f, 3000.125f), Yaw = 0.75f } },
            TelegraphPositionData =
            {
                new W.Spell.ServerSpellStart.TelegraphPosition { TelegraphId = 0xBEEF, AttachedUnitId = 4001, TargetFlags = 3, Position = At(4f, 5f, 6f), Yaw = -1.5f },
                new W.Spell.ServerSpellStart.TelegraphPosition { TelegraphId = 2, AttachedUnitId = 4001, TargetFlags = 3, Position = At(7f, 8f, 9f), Yaw = 3.0f, Pitch = 0.5f },
            },
        }.Write)),
        ["spell_go"] = Hex(Bits(new W.Spell.ServerSpellGo
        {
            ServerUniqueId = 12,
            PrimaryDestination = At(1.5f, -2.25f, 3000.125f),
            Phase = -1,
            TargetInfoData =
            {
                new W.Shared.TargetInfo
                {
                    UnitId = 4001,
                    TargetFlags = 1,
                    InstanceCount = 1,
                    CombatResult = GS.Spell.CombatResult.Hit,
                    EffectInfoData = { new W.Shared.EffectInfo { Spell4EffectId = 0x7FFFF, EffectUniqueId = 5, TimeRemaining = -1 } },
                },
                new W.Shared.TargetInfo
                {
                    UnitId = 5002,
                    TargetFlags = 1,
                    InstanceCount = 1,
                    CombatResult = GS.Spell.CombatResult.Hit,
                    EffectInfoData =
                    {
                        new W.Shared.EffectInfo
                        {
                            Spell4EffectId = 1234,
                            EffectUniqueId = 6,
                            TimeRemaining = -1,
                            InfoType = 1,
                            EffectResultData = new W.Spell.SpellEffectResult
                            {
                                RawDamage = 100,
                                RawScaledDamage = 100,
                                ShieldAbsorbAmount = 20,
                                AdjustedDamage = 77,
                                CombatResult = GS.Spell.CombatResult.Critical,
                                DamageType = GS.Spell.DamageType.Tech,
                            },
                        },
                    },
                },
            },
            InitialPositionData = { new W.Shared.InitialPosition { UnitId = 4001, TargetFlags = 3, Position = At(1.5f, -2.25f, 3000.125f), Yaw = 0.75f } },
            TelegraphPositionData = { new W.Shared.TelegraphPosition { TelegraphId = 9, AttachedUnitId = 4001, TargetFlags = 3, Position = At(4f, 5f, 6f), Yaw = -1.5f } },
        }.Write)),
        ["spell_cast_result"] = Hex(Bits(new W.Spell.ServerSpellCastResult { Spell4Id = 0x3FFFF, CastResult = GS.Spell.CastResult.SpellNoCharges }.Write)),
        ["spell_interrupted"] = Hex(Bits(new W.Spell.ServerSpellInterrupted1 { ServerUniqueId = 13, CastResult = GS.Spell.CastResult.SpellCancelled, CancelCast = true }.Write)),
        ["spell_cooldown_start"] = Hex(Bits(new W.Spell.ServerSpellCooldownStart
        {
            Cooldown = new W.Shared.Cooldown { Type = 1, TypeId = 0x2ABCD, SpellId = 0x2ABCD, TimeRemaining = 8000 },
        }.Write)),
        ["spell_ability_charges"] = Hex(Bits(new W.Abilities.ServerSpellAbilityCharges { SpellId = 0x1F00F, AbilityChargeCount = 2 }.Write)),
        ["entity_target_unit"] = Hex(Bits(new W.ServerEntityTargetUnit { UnitId = 4001, NewTargetId = 5002, ThreatLevel = 0 }.Write)),
        ["entity_death_state"] = Hex(Bits(new W.ServerEntityDeathState { UnitId = 5002, Dead = true, Reason = 0, RezHealth = 0 }.Write)),
        ["unit_entered_combat"] = Hex(Bits(new W.ServerUnitEnteredCombat { UnitId = 5002, InCombat = true }.Write)),
        ["entity_threat_list_update"] = Hex(Bits(new W.ServerEntityThreatListUpdate
        {
            SrcUnitId = 5002,
            ThreatUnitIds = new uint[] { 4001, 4002, 0, 0, 0 },
            ThreatLevels = new uint[] { 300, 1, 0, 0, 0 },
        }.Write)),
        ["entity_threat_update"] = Hex(Bits(new W.ServerEntityThreatUpdate { UnitId = 5002, TargetId = 4001, ThreatLevel = 0 }.Write)),
        ["entity_stand_state"] = Hex(Bits(new W.ServerEntityStandState { Guid = 5002, StandState = GS.Entity.StandState.State0, EmoteId = 0x3ABC }.Write)),
        ["combat_log_deflect"] = Hex(Bits(new W.ServerCombatLog
        {
            CombatLog = new NexusForever.Network.World.Combat.CombatLogDeflect
            {
                BMultiHit = false,
                CastData = new NexusForever.Network.World.Combat.CombatLogCastData { CasterId = 4001, TargetId = 5002, SpellId = 0x2ABCD, CombatResult = GS.Spell.CombatResult.Hit },
            },
        }.Write)),
    };
}

// ---------------------------------------------------------------- world server: creatures, experience and death
{
    T ReadClient<T>(byte[] data) where T : IReadable, new()
    {
        var message = new T();
        using var reader = new GamePacketReader(new MemoryStream(data));
        message.Read(reader);
        return message;
    }

    byte[] clientAccept = Bits(w => { w.Write(4001u); w.Write((byte)0x55, 7u); w.Write(GS.Entity.ResurrectionType.WakeHere, 32u); });
    var acceptRead = ReadClient<W.ClientResurrectAccept>(clientAccept);
    if (acceptRead.UnitId != 4001u || acceptRead.Unknown1 != 0x55 || acceptRead.RezType != GS.Entity.ResurrectionType.WakeHere)
        throw new Exception("ClientResurrectAccept");

    root["world_creatures"] = new JsonObject
    {
        ["client_resurrect_accept"] = Hex(clientAccept),
        ["experience_gained"] = Hex(Bits(new W.ServerExperienceGained
        {
            TotalXpGained = 150,
            RestXpAmount = 50,
            SignatureXpAmount = 0,
            Reason = WStatic.ExpReason.KillCreature,
            UnitTarget = 5002,
        }.Write)),
        ["spell_update"] = Hex(Bits(new W.Abilities.ServerSpellUpdate { Spell4BaseId = 0x2ABCD, TierIndex = 1, SpecIndex = 0, Activated = true }.Write)),
        ["player_health_update"] = Hex(Bits(new W.ServerPlayerHealthUpdate { UnitId = 4001, Health = 367, Mask = W.Shared.UpdateHealthMask.FallDamage }.Write)),
        ["entity_aggro_switch"] = Hex(Bits(new W.ServerEntityAggroSwitch { UnitId = 5002, TargetId = 4001 }.Write)),
        ["resurrection_show"] = Hex(Bits(new W.ServerResurrectionShow
        {
            GhostId = 4003,
            RezCost = 0,
            TimeUntilRezMs = 0,
            Dead = true,
            ShowRezFlags = GS.Entity.ResurrectionType.WakeHere | GS.Entity.ResurrectionType.WakeHereServiceToken,
            HasCasterRezRequest = false,
            TimeUntilWakeHereMs = 1800000,
            TimeUntilForceRezMs = 7,
        }.Write)),
        ["resurrection_update"] = Hex(Bits(new W.ServerResurrectionUpdate { ShowRezFlags = GS.Entity.ResurrectionType.None, HasCasterRezRequest = true }.Write)),
        ["ghost_model"] = Hex(Bits(w =>
        {
            w.Write(GS.Entity.EntityType.Ghost, 6u);
            new WE.Model.GhostEntityModel
            {
                Name = "Étoile",
                Race = (GS.Entity.Race)4,
                Class = (GS.Entity.Class)5,
                Sex = (GS.Entity.Sex)1,
                GuildName = "Nexus",
                GuildType = GS.Guild.GuildType.Guild,
                GuildIds = { 0x0102030405060708ul },
                Title = 0x3ABC,
            }.Write(w);
        })),
    };
}

// ---------------------------------------------------------------- world server: loot, vendors and currencies
{
    T ReadClient<T>(byte[] data) where T : IReadable, new()
    {
        var message = new T();
        using var reader = new GamePacketReader(new MemoryStream(data));
        message.Read(reader);
        return message;
    }

    byte[] clientLootItem = Bits(w => { w.Write(5002u); w.Write(17u); w.Write(true); });
    var lootRead = ReadClient<W.Loot.ClientLootItem>(clientLootItem);
    if (lootRead.OwnerUnitId != 5002u || lootRead.LootUnitId != 17u || !lootRead.Request)
        throw new Exception("ClientLootItem");
    byte[] clientInteract = Bits(w => { w.Write(5002u); w.Write(GS.Entity.InteractionType.Vendor, 7u); });
    var interactRead = ReadClient<W.ClientEntityInteract>(clientInteract);
    if (interactRead.UnitId != 5002u || interactRead.Type != GS.Entity.InteractionType.Vendor)
        throw new Exception("ClientEntityInteract");
    byte[] clientPurchase = Bits(w => { w.Write(3u); w.Write(20u); });
    var purchaseRead = ReadClient<W.Item.ClientVendorPurchase>(clientPurchase);
    if (purchaseRead.StockUniqueId != 3u || purchaseRead.PurchaseQuantity != 20u)
        throw new Exception("ClientVendorPurchase");
    byte[] clientSell = Bits(w => { w.Write(0u, 9u); w.Write(12u); w.Write(4u); });
    var sellRead = ReadClient<W.Item.ClientVendorSell>(clientSell);
    if ((uint)sellRead.ItemLocation.Location != 0 || sellRead.ItemLocation.BagIndex != 12 || sellRead.Quantity != 4)
        throw new Exception("ClientVendorSell");
    byte[] clientBuyback = Bits(w => w.Write(7u));
    if (ReadClient<W.Item.ClientBuybackItemFromVendor>(clientBuyback).UniqueId != 7u)
        throw new Exception("ClientBuybackItemFromVendor");

    W.Loot.LootItem Loot(uint id, GS.Loot.LootItemType type, uint staticId, uint amount, bool delivered) => new()
    {
        LootUnitId = id,
        Type = type,
        StaticId = staticId,
        Amount = amount,
        CanLoot = true,
        Delivered = delivered,
        RollTime = 0x01020304,
        RandomCircuitData = 0x0102030405060708ul,
        RandomGlyphData = 0x0A0B0C0D,
        ItemQuality2Id = 3,
    };
    var masterLoot = Loot(18, GS.Loot.LootItemType.StaticItem, 0x2ABCD, 1, false);
    masterLoot.OnlyMasterLootable = true;
    masterLoot.RequiresRoll = true;
    masterLoot.MasterList.Add(new W.Shared.Identity { RealmId = 1, Id = 0x0000000100000002ul });

    var buyback = new W.Item.BuybackItem { UniqueId = 7, Item2Id = 0x2ABCD, Quantity = 4, MakerCharacterId = 0x0102030405060708ul, WorldReq_Item2Id = 0x3FFFF };
    buyback.ChargeAmounts[0] = 5;
    buyback.ChargeAmounts[4] = 9;
    buyback.GlyphItem2Ids[7] = 11;
    buyback.CurrencyAmount[0] = 1234;
    buyback.CurrencyAmount[1] = 0x0102030405060708ul;
    buyback.CurrencyTypeId[0] = GS.Entity.CurrencyType.Credits;
    buyback.CurrencyTypeId[1] = GS.Entity.CurrencyType.WarCoin;

    var vendor = new W.Item.ServerVendorItemsUpdated
    {
        VendorUnitId = 5002,
        BuyPriceMultiplier = 1.5f,
        SellPriceMultiplier = 0.75f,
        InitialList = true,
        Failed = true,
        ClearList = false,
    };
    vendor.VendorGroups.Add(new W.Item.ServerVendorItemsUpdated.VendorGroup { GroupIndex = 1, LocalisedTextId = 0x123456 });
    vendor.VendorItems.Add(new W.Item.ServerVendorItemsUpdated.VendorItem
    {
        StockUniqueId = 3,
        StaticDbId = 0x2ABCD,
        VendorGroupId = 1,
        ExchangeRate = 0,
        // `VendorInfo.Build` leaves these unset, and writing them then fails: see StarCore's vendor module.
        CircuitData = new(),
        GlyphData = new(),
        ExtraCost1 = new W.Item.ServerVendorItemsUpdated.VendorItem.ItemExtraCost { ExtraCostType = GS.Entity.ItemExtraCostType.Currency, Quantity = 250, ItemOrCurrencyId = 15 },
        ExtraCost2 = new W.Item.ServerVendorItemsUpdated.VendorItem.ItemExtraCost { ExtraCostType = GS.Entity.ItemExtraCostType.Item, Quantity = 2, ItemOrCurrencyId = 0x2ABCE },
    });
    vendor.VendorItems.Add(new W.Item.ServerVendorItemsUpdated.VendorItem
    {
        StockUniqueId = 4,
        StaticDbId = 12,
        CircuitData = new(),
        GlyphData = new(),
        ExtraCost1 = new(),
        ExtraCost2 = new(),
    });

    root["world_loot"] = new JsonObject
    {
        ["client_loot_item"] = Hex(clientLootItem),
        ["client_entity_interact"] = Hex(clientInteract),
        ["client_vendor_purchase"] = Hex(clientPurchase),
        ["client_vendor_sell"] = Hex(clientSell),
        ["client_buyback_item"] = Hex(clientBuyback),
        ["loot_notify"] = Hex(Bits(new W.Loot.ServerLootNotify
        {
            OwnerUnitId = 5002,
            ParentUnitId = 0,
            Explosion = false,
            LootItems = { Loot(17, GS.Loot.LootItemType.Cash, 1, 245, false), masterLoot },
        }.Write)),
        ["loot_grant"] = Hex(Bits(new W.Loot.ServerLootGrant { OwnerUnitId = 5002, LooterUnitId = 4001, LootItem = Loot(17, GS.Loot.LootItemType.Cash, 1, 245, false) }.Write)),
        ["loot_remove"] = Hex(Bits(new W.Loot.ServerLootRemove { OwnerUnitId = 5002 }.Write)),
        ["loot_can_loot"] = Hex(Bits(new W.Loot.ServerLootCanLoot { LootUnitId = 17 }.Write)),
        ["vendor_items_updated"] = Hex(Bits(vendor.Write)),
        ["buyback_item_updated"] = Hex(Bits(new W.Item.ServerBuybackItemUpdated { BuybackItem = buyback }.Write)),
        ["buyback_item_removed"] = Hex(Bits(new W.Item.ServerBuybackItemRemoved { UniqueId = 7 }.Write)),
        ["buyback_items"] = Hex(Bits(new W.Item.ServerBuybackItems { BuybackItems = { buyback, new W.Item.BuybackItem { UniqueId = 8, Item2Id = 12, Quantity = 1 } } }.Write)),
        ["combat_reward"] = Hex(Bits(new W.ServerCombatReward { Stat = 0, NewValue = 0x0102030405060708ul, CombatRewardId = 3, TargetUnitId = 5002 }.Write)),
        ["channel_update_loot"] = Hex(Bits(new W.ServerChannelUpdateLoot { CurrencyId = GS.Entity.CurrencyType.Credits, Amount = 245, SignatureBonus = 12 }.Write)),
        ["generic_error"] = Hex(Bits(new W.Info.ServerGenericError { Error = WStatic.GenericError.VendorNotEnoughCash }.Write)),
    };
}

// ---------------------------------------------------------------- world server: quests and the communicator
{
    T ReadClient<T>(byte[] data) where T : IReadable, new()
    {
        var message = new T();
        using var reader = new GamePacketReader(new MemoryStream(data));
        message.Read(reader);
        return message;
    }

    byte[] clientAccept = Bits(w => { w.Write(300u, 9u); w.Write(0u); w.Write((ushort)5123, 15u); });
    var acceptRead = ReadClient<W.ClientQuestAccept>(clientAccept);
    if ((uint)acceptRead.ItemLocation.Location != 300u || acceptRead.QuestId != 5123)
        throw new Exception("ClientQuestAccept");
    byte[] clientComplete = Bits(w => { w.Write((ushort)5123, 15u); w.Write((ushort)4321, 15u); w.Write(true); });
    var completeRead = ReadClient<W.ClientQuestComplete>(clientComplete);
    if (completeRead.QuestId != 5123 || completeRead.RewardSelection != 4321 || !completeRead.IsCommunicatorMsg)
        throw new Exception("ClientQuestComplete");
    byte[] clientAbandon = Bits(w => w.Write((ushort)5123, 15u));
    if (ReadClient<W.ClientQuestAbandon>(clientAbandon).QuestId != 5123)
        throw new Exception("ClientQuestAbandon");
    byte[] clientTracked = Bits(w => { w.Write((ushort)5123, 15u); w.Write(true); });
    var trackedRead = ReadClient<W.ClientQuestSetTracked>(clientTracked);
    if (trackedRead.QuestId != 5123 || !trackedRead.Tracked)
        throw new Exception("ClientQuestSetTracked");
    byte[] clientIgnore = Bits(w => { w.Write((ushort)5123, 15u); w.Write(true); });
    var ignoreRead = ReadClient<W.ClientQuestSetIgnore>(clientIgnore);
    if (ignoreRead.QuestId != 5123 || !ignoreRead.Ignore)
        throw new Exception("ClientQuestSetIgnore");
    byte[] clientRetry = Bits(w => w.Write((ushort)5123, 15u));
    if (ReadClient<W.ClientQuestRetry>(clientRetry).QuestId != 5123)
        throw new Exception("ClientQuestRetry");
    byte[] clientCommunicator = Bits(w => { w.Write(5123u, 15u); w.Write(true); });
    var communicatorRead = ReadClient<W.ClientCommunicatorAction>(clientCommunicator);
    if (communicatorRead.QuestId != 5123u || !communicatorRead.Engaged)
        throw new Exception("ClientCommunicatorAction");
    byte[] clientActivateCast = Bits(w => { w.Write(77u); w.Write(5002u); });
    var activateCastRead = ReadClient<W.Spell.ClientActivateUnitCast>(clientActivateCast);
    if (activateCastRead.ClientSpellCastUniqueId != 77u || activateCastRead.UnitId != 5002u)
        throw new Exception("ClientActivateUnitCast");
    byte[] clientActivate = Bits(w => w.Write(5002u));
    if (ReadClient<W.Spell.ClientActivateUnit>(clientActivate).UnitId != 5002u)
        throw new Exception("ClientActivateUnit");

    var init = new W.ServerQuestInit { DailyRandomSeed = 0x1122334455667788ul };
    init.Completed.Add(new W.ServerQuestInit.QuestComplete { QuestId = 5123, CompletedToday = true });
    init.Completed.Add(new W.ServerQuestInit.QuestComplete { QuestId = 12, CompletedToday = false });
    init.Inactive.Add(new W.ServerQuestInit.QuestInactive { QuestId = 0x7FFF, State = GS.Quest.QuestState.Mentioned });
    var active = new W.ServerQuestInit.QuestActive
    {
        QuestId = 4000,
        State = GS.Quest.QuestState.Accepted,
        QuestObjectiveId = 0x01020304,
        Flags = GS.Quest.QuestStateFlags.Tracked,
        QuestTimeElapsed = 90000,
    };
    active.Objectives.Add(new W.ServerQuestInit.QuestActive.Objective { Progress = 3, TimeElapsed = 5 });
    active.Objectives.Add(new W.ServerQuestInit.QuestActive.Objective { Progress = 1000, TimeElapsed = 0x0A0B0C0D });
    init.Active.Add(active);
    init.Active.Add(new W.ServerQuestInit.QuestActive { QuestId = 4001, State = GS.Quest.QuestState.Achieved });

    root["world_quest"] = new JsonObject
    {
        ["client_quest_accept"] = Hex(clientAccept),
        ["client_quest_complete"] = Hex(clientComplete),
        ["client_quest_abandon"] = Hex(clientAbandon),
        ["client_quest_set_tracked"] = Hex(clientTracked),
        ["client_quest_set_ignore"] = Hex(clientIgnore),
        ["client_quest_retry"] = Hex(clientRetry),
        ["client_communicator_action"] = Hex(clientCommunicator),
        ["client_activate_unit_cast"] = Hex(clientActivateCast),
        ["client_activate_unit"] = Hex(clientActivate),
        ["quest_init"] = Hex(Bits(init.Write)),
        ["quest_state_change"] = Hex(Bits(new W.ServerQuestStateChange { QuestId = 5123, QuestState = GS.Quest.QuestState.Botched, QuestObjectiveId = 0x01020304 }.Write)),
        ["quest_objective_update"] = Hex(Bits(new W.ServerQuestObjectiveUpdate { QuestId = 5123, QuestObjectiveIndex = 2, Completed = 750 }.Write)),
        ["dialog_start"] = Hex(Bits(new W.ServerDialogStart { DialogUnitId = 5002, Unused = true }.Write)),
        ["communicator_message"] = Hex(Bits(new W.Story.ServerCommunicatorMessage { CommunicatorMessagesId = 0x4ABC, CheckConditions = true }.Write)),
    };
}

// ---------------------------------------------------------------- chat channels and whispers
{
    var chatServices = new ServiceCollection();
    chatServices.AddNetworkWorldChat();
    var chatProvider = chatServices.BuildServiceProvider();
    T ReadClient<T>(byte[] data) where T : IReadable, new()
    {
        var message = new T();
        using var reader = new GamePacketReader(new MemoryStream(data));
        message.Read(reader);
        return message;
    }
    void Channel(GamePacketWriter w, uint type, ulong chatId) { w.Write(type, 14u); w.Write(chatId); }

    byte[] clientWhisper = Bits(w =>
    {
        w.WriteStringWide("Étoile Filante"); w.WriteStringWide(""); w.WriteStringWide("Psst !");
        w.Write(0u, 5u); w.Write((ushort)42); w.Write(true);
    });
    var whisperRead = new W.Chat.ClientChatWhisper(chatProvider);
    using (var reader = new GamePacketReader(new MemoryStream(clientWhisper)))
        whisperRead.Read(reader);
    if (whisperRead.ToName != "Étoile Filante" || whisperRead.Message != "Psst !" || whisperRead.ChatMessageId != 42 || !whisperRead.IsAccountWhisper)
        throw new Exception("ClientChatWhisper");
    byte[] clientJoin = Bits(w => { w.Write(18u, 14u); w.WriteStringWide("Rôlistes"); w.WriteStringWide("secret"); w.Write(3u); });
    var joinRead = ReadClient<W.Chat.ClientChatJoin>(clientJoin);
    if ((uint)joinRead.Type != 18u || joinRead.Name != "Rôlistes" || joinRead.Password != "secret" || joinRead.Order != 3u)
        throw new Exception("ClientChatJoin");
    byte[] clientLeave = Bits(w => Channel(w, 18u, 0x0102030405060708ul));
    if (ReadClient<W.Chat.ClientChatLeave>(clientLeave).Channel.ChatId != 0x0102030405060708ul)
        throw new Exception("ClientChatLeave");
    byte[] clientList = Bits(w => Channel(w, 18u, 77ul));
    if (ReadClient<W.Chat.ClientChatList>(clientList).Channel.ChatId != 77ul)
        throw new Exception("ClientChatList");
    byte[] clientKick = Bits(w => { Channel(w, 18u, 77ul); w.WriteStringWide("Gêneur"); });
    if (ReadClient<W.Chat.ClientChatKick>(clientKick).CharacterName != "Gêneur")
        throw new Exception("ClientChatKick");
    byte[] clientModerator = Bits(w => { Channel(w, 18u, 77ul); w.WriteStringWide("Aide"); w.Write(true); });
    var moderatorRead = ReadClient<W.Chat.ClientChatModerator>(clientModerator);
    if (moderatorRead.CharacterName != "Aide" || !moderatorRead.MakeModerator)
        throw new Exception("ClientChatModerator");
    byte[] clientMute = Bits(w => { Channel(w, 18u, 77ul); w.WriteStringWide("Bavard"); w.Write(true); });
    var muteRead = ReadClient<W.Chat.ClientChatMute>(clientMute);
    if (muteRead.CharacterName != "Bavard" || !muteRead.Muted)
        throw new Exception("ClientChatMute");
    byte[] clientOwner = Bits(w => { Channel(w, 18u, 77ul); w.WriteStringWide("Héritier"); });
    if (ReadClient<W.Chat.ClientChatOwner>(clientOwner).CharacterName != "Héritier")
        throw new Exception("ClientChatOwner");
    byte[] clientPassword = Bits(w => { Channel(w, 18u, 77ul); w.WriteStringWide("nouveau"); });
    if (ReadClient<W.Chat.ClientChatPassword>(clientPassword).Password != "nouveau")
        throw new Exception("ClientChatPassword");

    var custom = new W.Chat.Channel { ChatChannelId = GS.Chat.ChatChannelType.Custom, ChatId = 77ul };
    root["world_chat"] = new JsonObject
    {
        ["client_whisper"] = Hex(clientWhisper),
        ["client_join"] = Hex(clientJoin),
        ["client_leave"] = Hex(clientLeave),
        ["client_list"] = Hex(clientList),
        ["client_kick"] = Hex(clientKick),
        ["client_moderator"] = Hex(clientModerator),
        ["client_mute"] = Hex(clientMute),
        ["client_owner"] = Hex(clientOwner),
        ["client_password"] = Hex(clientPassword),
        ["whisper_fail"] = Hex(Bits(new W.Chat.ServerChatWhisperFail { CharacterTo = "Absent", IsAccountWhisper = true, ChatMessageId = 42 }.Write)),
        ["join_result"] = Hex(Bits(new W.Chat.ServerChatJoinResult { ChatChannelId = GS.Chat.ChatChannelType.Custom, Name = "Rôlistes", Result = GS.Chat.ChatResult.TooManyCustomChannels }.Write)),
        ["join"] = Hex(Bits(new W.Chat.ServerChatJoin { Channel = custom, Name = "Rôlistes", MemberCount = 3, Flags = GS.Chat.ChatChannelMemberFlags.Owner | GS.Chat.ChatChannelMemberFlags.Moderator, Order = 2 }.Write)),
        ["leave"] = Hex(Bits(new W.Chat.ServerChatLeave { Channel = custom, Leave = GS.Chat.ChatChannelLeaveReason.Kicked }.Write)),
        ["list"] = Hex(Bits(new W.Chat.ServerChatList
        {
            Type = GS.Chat.ChatChannelType.Custom, ChannelId = 77ul, Names = ["Étoile", "Aide"],
            Flags = [GS.Chat.ChatChannelMemberFlags.Owner, GS.Chat.ChatChannelMemberFlags.Muted]
        }.Write)),
        ["action"] = Hex(Bits(new W.Chat.ServerChatAction { Channel = custom, NameActor = "Étoile", NameActedOn = "Aide", Action = GS.Chat.ChatChannelAction.AddModerator }.Write)),
        ["zone_change"] = Hex(Bits(new W.Chat.ServerChatZoneChange { WorldZoneId = 0x4ABC }.Write)),
    };

    byte[] clientWho = Bits(w =>
    {
        w.Write(9u);
        w.Write(0u, 4u); w.Write(10u); w.Write(21u);
        w.Write(1u, 4u); w.Write(3u, 14u);
        w.Write(2u, 4u); w.Write(2u, 3u);
        w.Write(3u, 4u); w.Write(5u, 14u);
        w.Write(4u, 4u); w.Write(0x1234u, 15u);
        w.Write(5u, 4u); w.WriteStringWide("Guilde");
        w.Write(6u, 4u); w.WriteStringWide("Joueur");
        w.Write(7u, 4u); w.WriteStringWide("rech"); w.Write(0u, 14u); w.Write(4u, 3u); w.Write(7u, 14u); w.Write(0u, 15u); w.Write(0u, 14u);
        w.Write(8u, 4u); w.Write(166u, 14u);
        w.Write(2u); w.Write(2u); w.Write(5u);
    });
    var whoRead = ReadClient<W.Who.ClientWhoRequest>(clientWho);
    if (whoRead.Parameters.Count != 9 || whoRead.ParameterGroupCounts.Count != 2 || whoRead.ParameterGroupCounts[1] != 5u
        || ((W.Who.Parameter.WhoParameterLevel)whoRead.Parameters[0].Data).TopLevel != 21u
        || ((W.Who.Parameter.WhoParameterCombo)whoRead.Parameters[7].Data).SearchString != "rech"
        || (uint)((W.Who.Parameter.WhoParameterCombo)whoRead.Parameters[7].Data).ClassId != 7u
        || (uint)((W.Who.Parameter.WhoParameterFaction)whoRead.Parameters[8].Data).Faction2Id != 166u)
        throw new Exception("ClientWhoRequest");
    root["world_who"] = new JsonObject
    {
        ["client_who_request"] = Hex(clientWho),
        ["who_response"] = Hex(Bits(new W.Who.ServerWhoResponse
        {
            Result = GS.Who.WhoResult.Partial,
            Players =
            [
                new W.Who.ServerWhoResponse.WhoPlayer
                {
                    Name = "Étoile", Realm = "StarCore", Level = 50, Race = GS.Entity.Race.Mordesh, Class = GS.Entity.Class.Medic,
                    Sex = GS.Entity.Sex.Female, Faction = GS.Reputation.Faction.Exile, Path = GS.PlayerPath.Path.Explorer, Zone = 0x4ABC
                },
                new W.Who.ServerWhoResponse.WhoPlayer { Name = "B", Realm = "", Level = 1, Zone = 1 },
            ]
        }.Write)),
    };
}

// ---------------------------------------------------------------- world server: friends (phase 5 step 2)
{
    T ReadClient<T>(byte[] data) where T : IReadable, new()
    {
        var message = new T();
        using var reader = new GamePacketReader(new MemoryStream(data));
        message.Read(reader);
        return message;
    }
    byte[] addByName = Bits(w => { w.WriteStringWide("Étoile Filante"); w.WriteStringWide(""); w.Write(3u, 4u); w.WriteStringWide("rivale"); });
    var addByNameRead = ReadClient<W.Friendship.ClientFriendshipAddByName>(addByName);
    if (addByNameRead.Name != "Étoile Filante" || addByNameRead.RealmName != "" || addByNameRead.Type != GS.Friendship.FriendshipType.Rival || addByNameRead.Note != "rivale")
        throw new Exception("ClientFriendshipAddByName");
    byte[] addByIdentity = Bits(w => { w.Write(1u, 14u); w.Write(0x0102030405060708ul); w.Write(1u, 4u); w.WriteStringWide(""); });
    var addByIdentityRead = ReadClient<W.Friendship.ClientFriendshipAddByIdentity>(addByIdentity);
    if (addByIdentityRead.Target.RealmId != 1 || addByIdentityRead.Target.Id != 0x0102030405060708ul || addByIdentityRead.Type != GS.Friendship.FriendshipType.Ignore)
        throw new Exception("ClientFriendshipAddByIdentity");
    byte[] inviteResponse = Bits(w => { w.Write(77ul); w.Write(3u, 3u); });
    var inviteResponseRead = ReadClient<W.Friendship.ClientFriendshipInviteResponse>(inviteResponse);
    if (inviteResponseRead.InviteId != 77ul || inviteResponseRead.Response != GS.Friendship.FriendshipResponse.Ignore)
        throw new Exception("ClientFriendshipInviteResponse");
    byte[] inviteSeen = Bits(w => { w.Write(2u, 16u); w.Write(5ul); w.Write(6ul); });
    var inviteSeenRead = ReadClient<W.Friendship.ClientFriendshipInviteMarkSeen>(inviteSeen);
    if (inviteSeenRead.FriendInviteIds.Count != 2 || inviteSeenRead.FriendInviteIds[1] != 6ul)
        throw new Exception("ClientFriendshipInviteMarkSeen");
    byte[] getLocations = Bits(w => { w.Write(1u, 8u); w.Write(1u, 14u); w.Write(9ul); w.Write(2u, 8u); w.Write(3ul); w.Write(4ul); });
    var getLocationsRead = ReadClient<W.Friendship.ClientFriendshipGetLocations>(getLocations);
    if (getLocationsRead.FriendIdentities.Count != 1 || getLocationsRead.FriendIdentities[0].Id != 9ul || getLocationsRead.AccountFriendIds.Count != 2 || getLocationsRead.AccountFriendIds[1] != 4ul)
        throw new Exception("ClientFriendshipGetLocations");
    byte[] removeByIdentity = Bits(w => { w.Write(1u, 14u); w.Write(12ul); w.Write(4u, 4u); });
    var removeByIdentityRead = ReadClient<W.Friendship.ClientFriendshipRemoveByIdentity>(removeByIdentity);
    if (removeByIdentityRead.PlayerIdentity.Id != 12ul || removeByIdentityRead.Type != GS.Friendship.FriendshipType.FriendAndRival)
        throw new Exception("ClientFriendshipRemoveByIdentity");
    byte[] privateData = Bits(w => { w.Write(31ul); w.Write(2u); w.WriteStringWide("note privée"); });
    var privateDataRead = ReadClient<W.Friendship.ClientFriendshipAccountSetPrivateData>(privateData);
    if (privateDataRead.AccountFriendId != 31ul || privateDataRead.PrivateDataText != "note privée")
        throw new Exception("ClientFriendshipAccountSetPrivateData");
    byte[] infoRequest = Bits(w => { w.Write(2u, 4u); w.Write(1u, 14u); w.Write(40ul); });
    var infoRequestRead = ReadClient<W.Info.ClientPlayerInfoRequest>(infoRequest);
    if (infoRequestRead.Type != GS.Info.PlayerInfoRequestType.Friend || infoRequestRead.Identity.Id != 40ul)
        throw new Exception("ClientPlayerInfoRequest");

    W.Friendship.CharacterData Character() => new()
    {
        Name = "Étoile", PlayerIdentity = new W.Shared.Identity { RealmId = 1, Id = 40 }, Class = GS.Entity.Class.Medic,
        Race = GS.Entity.Race.Mordesh, Path = GS.PlayerPath.Path.Explorer, Level = 50, WorldZoneId = 0x4ABC, Faction = GS.Reputation.Faction.Exile
    };
    W.Shared.Identity Id(ulong id) => new() { RealmId = 1, Id = id };
    var friend = new W.Friendship.FriendData { FriendshipId = 3, PlayerIdentity = Id(40), Note = "amie", Type = GS.Friendship.FriendshipType.FriendAndRival };
    var locations = new W.Friendship.ServerFriendshipLocationUpdate();
    locations.FriendLocations.Add(new W.Friendship.ServerFriendshipLocationUpdate.FriendLocation { FriendshipId = 3, WorldZoneId = 0x1234 });
    locations.FriendLocations.Add(new W.Friendship.ServerFriendshipLocationUpdate.FriendLocation { FriendshipId = 4, WorldZoneId = 0 });
    var accountList = new W.Friendship.ServerFriendshipAccountList();
    var accountFriend = new W.Friendship.ServerFriendshipAccountList.AccountFriend
    {
        AccountId = 7, AccountFriendId = 8, PublicNote = "en ligne", DaysSinceLastLogin = -1.5f, PrivateNote = "copine",
        DisplayName = "joueur@starhome.local", Presence = GS.Chat.AccountPresenceState.Busy
    };
    accountFriend.CharacterList.Add(Character());
    accountList.FriendListData.Add(accountFriend);
    accountList.FriendListData.Add(new W.Friendship.ServerFriendshipAccountList.AccountFriend { AccountId = 9, AccountFriendId = 10 });
    var accountUpdate = new W.Friendship.ServerFriendshipAccountUpdate { AccountId = 7, State = GS.Chat.AccountPresenceState.Away };
    accountUpdate.Characters.Add(Character());

    root["world_friendship"] = new JsonObject
    {
        ["client_add_by_name"] = Hex(addByName),
        ["client_add_by_identity"] = Hex(addByIdentity),
        ["client_invite_response"] = Hex(inviteResponse),
        ["client_invite_mark_seen"] = Hex(inviteSeen),
        ["client_get_locations"] = Hex(getLocations),
        ["client_remove_by_identity"] = Hex(removeByIdentity),
        ["client_account_set_private_data"] = Hex(privateData),
        ["client_player_info_request"] = Hex(infoRequest),
        ["list"] = Hex(Bits(new W.Friendship.ServerFriendshipList { Friends = [friend, new W.Friendship.FriendData { FriendshipId = 4, PlayerIdentity = Id(41) }] }.Write)),
        ["add"] = Hex(Bits(new W.Friendship.ServerFriendshipAdd { Friend = friend }.Write)),
        ["remove"] = Hex(Bits(new W.Friendship.ServerFriendshipRemove { FriendshipId = 3 }.Write)),
        ["type_update"] = Hex(Bits(new W.Friendship.ServerFriendshipTypeUpdate { FriendshipId = 3, Type = GS.Friendship.FriendshipType.Rival }.Write)),
        ["set_note"] = Hex(Bits(new W.Friendship.ServerFriendshipSetNote { FriendshipId = 3, Note = "note" }.Write)),
        ["invite_list"] = Hex(Bits(new W.Friendship.ServerFriendshipInviteList
        {
            Invites =
            [
                new W.Friendship.ServerFriendshipInviteList.InviteData
                {
                    InviteId = 11, PlayerIdentity = Id(40), Seen = 1, ExpiryInDays = 6.75f, Note = "salut", Name = "Étoile",
                    Class = GS.Entity.Class.Esper, Path = GS.PlayerPath.Path.Settler, Level = 12
                },
            ]
        }.Write)),
        ["invite_remove"] = Hex(Bits(new W.Friendship.ServerFriendshipInviteRemove { InviteId = 11 }.Write)),
        ["level_update"] = Hex(Bits(new W.Friendship.ServerFriendshipLevelUpdate { Character = Id(40), Level = 13 }.Write)),
        ["last_online_update"] = Hex(Bits(new W.Friendship.ServerFriendshipLastOnlineUpdate { PlayerIdentity = Id(40), LastOnlineInDays = -0.25f }.Write)),
        ["location_update"] = Hex(Bits(locations.Write)),
        ["result"] = Hex(Bits(new W.Friendship.ServerFriendshipResult { Result = GS.Friendship.FriendshipResult.PlayerOnIgnored }.Write)),
        ["ignore_strangers_state"] = Hex(Bits(new W.Friendship.ServerFriendshipIgnoreStrangersState { Flags = 2 }.Write)),
        ["account_list"] = Hex(Bits(accountList.Write)),
        ["account_invite_list"] = Hex(Bits(new W.Friendship.ServerFriendshipAccountInviteList
        {
            AccountId = 7,
            FriendAccountInvites =
            [
                new W.Friendship.ServerFriendshipAccountInviteList.FriendAccountInviteInfo
                {
                    AccountFriendInviteId = 12, Type = GS.Friendship.FriendshipType.Account, DisplayName = "Pseudo", Note = "coucou",
                    DaysUntilExpired = 7f, Seen = 1
                },
            ]
        }.Write)),
        ["account_invite_remove"] = Hex(Bits(new W.Friendship.ServerFriendshipAccountInviteRemove { AccountId = 7, AccountFriendInviteId = 12 }.Write)),
        ["account_update"] = Hex(Bits(accountUpdate.Write)),
        ["account_presence_update"] = Hex(Bits(new W.Friendship.ServerFriendshipAccountPresenceUpdate { AccountId = 7, Presence = GS.Chat.AccountPresenceState.Invisible }.Write)),
        ["account_last_online_update"] = Hex(Bits(new W.Friendship.ServerFriendshipAccountLastOnlineUpdate { AccountId = 7, DaysSinceLastOnline = 2.5f }.Write)),
        ["account_character_level_update"] = Hex(Bits(new W.Friendship.ServerFriendshipAccountCharacterLevelUpdate { AccountId = 7, Character = Id(40), Level = 14 }.Write)),
        ["account_character_zone_changed"] = Hex(Bits(new W.Friendship.ServerFriendshipAccountCharacterZoneChanged
        {
            ZoneInfos = [new W.Friendship.ServerFriendshipAccountCharacterZoneChanged.FriendCharacterZoneInfo { AccountFriendId = 8, CharacterInNewZone = Id(40), WorldZoneId = 0x1234 }]
        }.Write)),
        ["account_display_name_update"] = Hex(Bits(new W.Friendship.ServerFriendshipAccountDisplayNameUpdate { AccountId = 7, DisplayName = "Pseudo" }.Write)),
        ["account_personal_status"] = Hex(Bits(new W.Friendship.ServerFriendshipAccountPersonalStatus
        {
            AccountPublicStatus = "statut", AccountNickname = "Pseudo", Presence = GS.Chat.AccountPresenceState.Away, BlockStrangerRequests = true
        }.Write)),
        ["account_private_note"] = Hex(Bits(new W.Friendship.ServerFriendshipAccountPrivateNote { AccountId = 7, PrivateNote = "privée" }.Write)),
        ["account_public_note"] = Hex(Bits(new W.Friendship.ServerFriendshipAccountPublicNote { AccountId = 7, PublicNote = "publique" }.Write)),
        ["account_removed"] = Hex(Bits(new W.Friendship.ServerFriendshipAccountRemoved { AccountFriendId = 8 }.Write)),
        ["player_info_basic"] = Hex(Bits(new W.Info.ServerPlayerInfoBasicResponse
        {
            BaseData = new W.Info.PlayerInfoBase { Identity = Id(40), Name = "Étoile", Faction = GS.Reputation.Faction.Dominion }
        }.Write)),
        ["player_info_full"] = Hex(Bits(new W.Info.ServerPlayerInfoFullResponse
        {
            BaseData = new W.Info.PlayerInfoBase { Identity = Id(40), Name = "Étoile", Faction = GS.Reputation.Faction.Exile },
            Path = GS.PlayerPath.Path.Scientist, Class = GS.Entity.Class.Warrior, Level = 20, IsLastLoggedOnInDaysSet = true, LastLoggedInDays = -3.5f
        }.Write)),
        ["player_info_missing"] = Hex(Bits(new W.Info.ServerPlayerInfoBasicResponse
        {
            BaseData = new W.Info.PlayerInfoBase { ResultCode = 1, Identity = Id(41) }
        }.Write)),
    };
}

// ---------------------------------------------------------------- world server: groups (phase 5 step 3)
{
    T ReadClient<T>(byte[] data) where T : IReadable, new()
    {
        var message = new T();
        using var reader = new GamePacketReader(new MemoryStream(data));
        message.Read(reader);
        return message;
    }
    W.Shared.Identity Id(ulong id) => new() { RealmId = 1, Id = id };

    byte[] invite = Bits(w => { w.WriteStringWide("Étoile"); w.WriteStringWide(""); });
    var inviteRead = ReadClient<W.ClientGroupInvite>(invite);
    if (inviteRead.Name != "Étoile" || inviteRead.RealmName != "")
        throw new Exception("ClientGroupInvite");
    byte[] inviteResponse = Bits(w => { w.Write(0x1122334455667788ul); w.Write(true); w.Write(7u); });
    var inviteResponseRead = ReadClient<W.ClientGroupInviteResponse>(inviteResponse);
    if (inviteResponseRead.GroupId != 0x1122334455667788ul || !inviteResponseRead.Response || inviteResponseRead.Unk1 != 7u)
        throw new Exception("ClientGroupInviteResponse");
    byte[] requestJoin = Bits(w => { w.WriteStringWide("Chef"); w.WriteStringWide("StarCore"); });
    var requestJoinRead = ReadClient<W.ClientGroupRequestJoin>(requestJoin);
    if (requestJoinRead.Name != "Chef" || requestJoinRead.RealmName != "StarCore")
        throw new Exception("ClientGroupRequestJoin");
    byte[] requestJoinResponse = Bits(w => { w.Write(9ul); w.Write(true); w.WriteStringWide("Étoile"); });
    var requestJoinResponseRead = ReadClient<W.ClientGroupRequestJoinResponse>(requestJoinResponse);
    if (requestJoinResponseRead.GroupId != 9ul || !requestJoinResponseRead.AcceptedRequest || requestJoinResponseRead.InviteeName != "Étoile")
        throw new Exception("ClientGroupRequestJoinResponse");
    byte[] kick = Bits(w => { w.Write(9ul); w.Write(1u, 14u); w.Write(41ul); });
    var kickRead = ReadClient<W.ClientGroupKick>(kick);
    if (kickRead.GroupId != 9ul || kickRead.TargetedPlayer.Id != 41ul || kickRead.TargetedPlayer.RealmId != 1)
        throw new Exception("ClientGroupKick");
    byte[] leave = Bits(w => { w.Write(9ul); w.Write(true); });
    var leaveRead = ReadClient<W.ClientGroupLeave>(leave);
    if (leaveRead.GroupId != 9ul || !leaveRead.ShouldDisband)
        throw new Exception("ClientGroupLeave");
    byte[] promote = Bits(w => { w.Write(9ul); w.Write(1u, 14u); w.Write(42ul); });
    var promoteRead = ReadClient<W.ClientGroupPromote>(promote);
    if (promoteRead.GroupId != 9ul || promoteRead.TargetedPlayer.Id != 42ul)
        throw new Exception("ClientGroupPromote");
    byte[] flagsChanged = Bits(w => { w.Write(9ul); w.Write(0x23u, 32u); });
    var flagsChangedRead = ReadClient<W.ClientGroupFlagsChanged>(flagsChanged);
    if (flagsChangedRead.GroupId != 9ul || flagsChangedRead.NewFlags != (GS.Group.GroupFlags.OpenWorld | GS.Group.GroupFlags.Raid | GS.Group.GroupFlags.JoinRequestClosed))
        throw new Exception("ClientGroupFlagsChanged");
    byte[] setRole = Bits(w => { w.Write(9ul); w.Write(1u, 14u); w.Write(41ul); w.Write(0x2000u, 32u); w.Write(0x40u, 32u); });
    var setRoleRead = ReadClient<W.ClientGroupSetRole>(setRole);
    if (setRoleRead.GroupId != 9ul || setRoleRead.TargetedPlayer.Id != 41ul || setRoleRead.CurrentFlags != GS.Group.GroupMemberInfoFlags.CanMark
        || setRoleRead.ChangedFlag != GS.Group.GroupMemberInfoFlags.Healer)
        throw new Exception("ClientGroupSetRole");
    byte[] lootRules = Bits(w => { w.Write(9ul); w.Write(0u, 3u); w.Write(3u, 3u); w.Write(4u, 4u); w.Write(0u, 2u); });
    var lootRulesRead = ReadClient<W.ClientGroupLootRulesChange>(lootRules);
    if (lootRulesRead.GroupId != 9ul || lootRulesRead.LootRulesUnderThreshold != GS.Group.LootRule.FreeForAll
        || lootRulesRead.LootRulesThresholdAndOver != GS.Group.LootRule.Master || lootRulesRead.Threshold != GS.Group.LootThreshold.Excellent
        || lootRulesRead.HarvestingRule != GS.Group.HarvestLootRule.RoundRobin)
        throw new Exception("ClientGroupLootRulesChange");
    byte[] mark = Bits(w => { w.Write(5u, 32u); w.Write(0x1234u); });
    var markRead = ReadClient<W.ClientGroupMark>(mark);
    if (markRead.Marker != GS.Group.GroupMarker.Pig || markRead.UnitId != 0x1234u)
        throw new Exception("ClientGroupMark");
    byte[] readyCheck = Bits(w => { w.Write(9ul); w.WriteStringWide("Prêts ?"); });
    var readyCheckRead = ReadClient<W.ClientGroupSendReadyCheck>(readyCheck);
    if (readyCheckRead.GroupId != 9ul || readyCheckRead.Message != "Prêts ?")
        throw new Exception("ClientGroupSendReadyCheck");

    // Every value set, those NexusForever never sets included, to check where each goes.
    W.Shared.GroupCharacter Character() => new()
    {
        Name = "Étoile", Faction = GS.Reputation.Faction.Exile, Race = GS.Entity.Race.Mordesh, Class = GS.Entity.Class.Medic,
        Sex = GS.Entity.Sex.Female, Level = 50, EffectiveLevel = 42, Path = GS.PlayerPath.Path.Explorer, Unknown4 = 0x1ABCD,
        GroupMemberId = 0x1234, MentoringTarget = Id(43), Unknown10 = 10, Unknown11 = 11, Unknown12 = 12, Unknown13 = 13,
        Unknown14 = 14, Unknown15 = 15, Unknown16 = 16, Unknown17 = 17, Unknown18 = 18, Unknown19 = 19, Unknown20 = 20,
        Unknown21 = 21, Unknown22 = 22, Realm = 1, WorldZoneId = 0x4ABC, MapId = 870, PhaseId = 1, SyncedToGroup = true,
        Unknown28 = 28, Unknown29 = 29,
        UnknownStruct1List = [new W.Shared.GroupCharacter.UnknownStruct1 { Unknown30 = 0x7ABC, Unknown31 = 0xBEEF }]
    };
    // As NexusForever maps them (`ToNetworkGroupCharacter`): no mentoring target.
    W.Shared.GroupCharacter Plain(string name) => new()
    {
        Name = name, Faction = GS.Reputation.Faction.Dominion, Race = GS.Entity.Race.Human, Class = GS.Entity.Class.Warrior,
        Sex = GS.Entity.Sex.Male, Level = 3, Path = GS.PlayerPath.Path.Soldier, Realm = 1, WorldZoneId = 2, MapId = 426,
        PhaseId = 1, SyncedToGroup = true
    };
    var leader = new W.Shared.GroupMember { MemberIdentity = Id(40), Flags = GS.Group.GroupMemberInfoFlags.GroupAdminFlags, Member = Character(), GroupIndex = 1 };
    var member = new W.Shared.GroupMember
    {
        MemberIdentity = Id(41), Flags = GS.Group.GroupMemberInfoFlags.CanMark | GS.Group.GroupMemberInfoFlags.Disconnected | GS.Group.GroupMemberInfoFlags.Tank,
        Member = Plain("B"), GroupIndex = 2
    };
    var group = new W.Shared.Group
    {
        GroupId = 0x1122334455667788, Flags = GS.Group.GroupFlags.OpenWorld | GS.Group.GroupFlags.JoinRequestOpen, MaxGroupSize = 5,
        LootRule = GS.Group.LootRule.NeedBeforeGreed, LootRuleThreshold = GS.Group.LootRule.RoundRobin, LootThreshold = GS.Group.LootThreshold.Good,
        LootRuleHarvest = GS.Group.HarvestLootRule.FirstTagger, MemberInfos = [leader, member], LeaderIdentity = Id(40), RealmId = 1,
        MarkerInfo = new W.Shared.GroupMarkerInfo
        {
            Markers = [new W.Shared.MarkerInfo { Marker = GS.Group.GroupMarker.Bomb, UnitId = 0x1234 }, new W.Shared.MarkerInfo { Marker = GS.Group.GroupMarker.UFO, UnitId = 7 }]
        }
    };
    var emptyGroup = new W.Shared.Group { GroupId = 9, LeaderIdentity = Id(40), MarkerInfo = new W.Shared.GroupMarkerInfo { Markers = [] } };
    var positions = new W.ServerGroupPositionUpdate { GroupId = 9, WorldId = 870 };
    positions.Updates.Add(new W.ServerGroupPositionUpdate.UnknownStruct0 { Identity = Id(40), Position = new WE.Position(new Vector3(1.5f, -2.25f, 3f)), WorldZoneId = 0x4ABC, Flags = 2 });
    positions.Updates.Add(new W.ServerGroupPositionUpdate.UnknownStruct0 { Identity = Id(41), Position = new WE.Position(new Vector3(-100f, 0f, 4096.5f)), WorldZoneId = 2 });

    root["world_group"] = new JsonObject
    {
        ["client_invite"] = Hex(invite),
        ["client_invite_response"] = Hex(inviteResponse),
        ["client_request_join"] = Hex(requestJoin),
        ["client_request_join_response"] = Hex(requestJoinResponse),
        ["client_kick"] = Hex(kick),
        ["client_leave"] = Hex(leave),
        ["client_promote"] = Hex(promote),
        ["client_flags_changed"] = Hex(flagsChanged),
        ["client_set_role"] = Hex(setRole),
        ["client_loot_rules_change"] = Hex(lootRules),
        ["client_mark"] = Hex(mark),
        ["client_send_ready_check"] = Hex(readyCheck),
        ["invite_result"] = Hex(Bits(new W.ServerGroupInviteResult { GroupId = 9, Name = "Étoile", Result = GS.Group.GroupInviteResult.PvpFlagRestriction }.Write)),
        ["invite_received"] = Hex(Bits(new W.ServerGroupInviteReceived { GroupId = 9, LeaderIndex = 0, InviterIndex = 1, Members = [Character(), Plain("B")] }.Write)),
        ["join"] = Hex(Bits(new W.ServerGroupJoin { TargetPlayer = Id(41), Group = group }.Write)),
        ["join_empty"] = Hex(Bits(new W.ServerGroupJoin { TargetPlayer = Id(40), Group = emptyGroup }.Write)),
        ["leave"] = Hex(Bits(new W.ServerGroupLeave { GroupId = 9, Reason = GS.Group.RemoveReason.Disband }.Write)),
        ["member_add"] = Hex(Bits(new W.ServerGroupMemberAdd { GroupId = 9, Unknown0 = 3, AddedMember = member }.Write)),
        ["remove"] = Hex(Bits(new W.ServerGroupRemove { GroupId = 9, Unk0 = 4, TargetPlayer = Id(41), Reason = GS.Group.RemoveReason.Kicked }.Write)),
        ["promote"] = Hex(Bits(new W.ServerGroupPromote { GroupId = 9, LeaderIndex = 2, NewLeader = Id(41) }.Write)),
        ["member_flags_changed"] = Hex(Bits(new W.ServerGroupMemberFlagsChanged
        {
            GroupId = 9, MemberIndex = 5, TargetedPlayer = Id(41), ChangedFlags = GS.Group.GroupMemberInfoFlags.GroupAdminFlags | GS.Group.GroupMemberInfoFlags.Ready, IsFromPromotion = true
        }.Write)),
        ["flags_changed"] = Hex(Bits(new W.ServerGroupFlagsChanged { GroupId = 9, Unk0 = 6, Flags = GS.Group.GroupFlags.Raid | GS.Group.GroupFlags.ReferralsClosed }.Write)),
        ["max_size_change"] = Hex(Bits(new W.ServerGroupMaxSizeChange { GroupId = 9, NewFlags = GS.Group.GroupFlags.OpenWorld | GS.Group.GroupFlags.Raid, NewMaxSize = 20 }.Write)),
        ["loot_rules_change"] = Hex(Bits(new W.ServerGroupLootRulesChange
        {
            GroupId = 9, UnknownDWord = 8, LootRulesUnderThreshold = GS.Group.LootRule.RoundRobin, LootRulesThresholdAndOver = GS.Group.LootRule.Master,
            LootThreshold = GS.Group.LootThreshold.Artifact, HarvestLootRule = GS.Group.HarvestLootRule.FirstTagger
        }.Write)),
        ["action_result"] = Hex(Bits(new W.ServerGroupActionResult { GroupId = 9, Identity = Id(41), Result = GS.Group.GroupActionResult.MarkingNotPermitted }.Write)),
        ["request_join_response"] = Hex(Bits(new W.ServerGroupRequestJoinResponse
        {
            GroupId = 9, MemberInfo = new W.Shared.GroupMember { MemberIdentity = Id(42), Member = Plain("C") }
        }.Write)),
        ["request_join_result"] = Hex(Bits(new W.ServerGroupRequestJoinResult { GroupId = 9, Name = "Chef", Result = GS.Group.GroupInviteResult.LeaderOffline, IsJoin = true }.Write)),
        ["referral"] = Hex(Bits(new W.ServerGroupReferral { GroupId = 9, InviteeIdentity = Id(42), InviteeName = "C" }.Write)),
        ["send_ready_check"] = Hex(Bits(new W.ServerGroupSendReadyCheck { GroupId = 9, Invoker = Id(40), Message = "Prêts ?" }.Write)),
        ["mark_unit"] = Hex(Bits(new W.ServerGroupMarkUnit { GroupId = 9, Marker = GS.Group.GroupMarker.Toaster, UnitId = 0x1234 }.Write)),
        ["member_stat_update"] = Hex(Bits(new W.ServerGroupMemberStatUpdate
        {
            GroupId = 9, TargetPlayer = Id(41), Level = 50, EffectiveLevel = 49, Unk1 = 0x1FFFF, GroupMemberId = 7,
            Health = 1234f, HealthMax = 2000f, Shield = 0.5f, ShieldMax = 300f, InterruptArmor = 1f, InterruptArmorMax = 2f,
            Absorption = 3f, AbsorptionMax = 4f, Mana = 100f, ManaMax = 1000f, HealingAbsorb = 5f, HealingAbsorbMax = 6f,
            PhaseFlags1 = 1, PhaseFlags2 = 3, Path = GS.PlayerPath.Path.Scientist
        }.Write)),
        ["position_update"] = Hex(Bits(positions.Write)),
        ["update_player_realm"] = Hex(Bits(new W.ServerGroupUpdatePlayerRealm
        {
            GroupId = 9, TargetPlayerIdentity = Id(41), RealmId = 1, ZoneId = 0x4ABC, MapId = 870, PhaseId = 1, IsSyncdToGroup = true
        }.Write)),
        ["entity_group_association"] = Hex(Bits(new W.ServerEntityGroupAssociation { UnitId = 0x1234, GroupId = 9 }.Write)),
    };
}

// ---------------------------------------------------------------- world server: guilds (phase 5 step 4)
{
    T ReadClient<T>(byte[] data) where T : IReadable, new()
    {
        var message = new T();
        using var reader = new GamePacketReader(new MemoryStream(data));
        message.Read(reader);
        return message;
    }
    W.Shared.Identity Id(ulong id) => new() { RealmId = 1, Id = id };
    void Part(GamePacketWriter w, uint part, uint a, uint b, uint c) { w.Write(part, 14u); w.Write(a, 14u); w.Write(b, 14u); w.Write(c, 14u); }

    byte[] register = Bits(w =>
    {
        w.Write(0x1234u); w.Write(1u, 4u); w.WriteStringWide("Les Étoiles"); w.WriteStringWide("Maître"); w.WriteStringWide("Conseil"); w.WriteStringWide("Membre");
        Part(w, 4, 1, 2, 3); Part(w, 105, 16383, 0, 7); Part(w, 200, 9, 8, 7); w.Write(true);
    });
    var registerRead = ReadClient<W.Guild.ClientGuildRegister>(register);
    if (registerRead.InteractionUnitId != 0x1234u || registerRead.GuildType != GS.Guild.GuildType.Guild || registerRead.GuildName != "Les Étoiles"
        || registerRead.MasterTitle != "Maître" || registerRead.CouncilTitle != "Conseil" || registerRead.MemberTitle != "Membre"
        || registerRead.GuildStandard.BackgroundIcon.GuildStandardPartId != 4 || registerRead.GuildStandard.BackgroundIcon.DyeColorRampId3 != 3
        || registerRead.GuildStandard.ForegroundIcon.GuildStandardPartId != 105 || registerRead.GuildStandard.ForegroundIcon.DyeColorRampId1 != 16383
        || registerRead.GuildStandard.ScanLines.GuildStandardPartId != 200 || registerRead.GuildStandard.ScanLines.DyeColorRampId3 != 7 || !registerRead.AlternateCost)
        throw new Exception("ClientGuildRegister");
    byte[] operation = Bits(w => { w.Write(1u, 14u); w.Write(0x1122334455667788ul); w.Write(9u); w.Write(0x8877665544332211ul); w.WriteStringWide("Étoile"); w.Write(21u, 6u); });
    var operationRead = ReadClient<W.Guild.ClientGuildOperation>(operation);
    if (operationRead.GuildIdentity.Id != 0x1122334455667788ul || operationRead.GuildIdentity.RealmId != 1 || operationRead.Rank != 9u
        || operationRead.Data.UInt64Data != 0x8877665544332211ul || operationRead.TextValue != "Étoile" || operationRead.Operation != GS.Guild.GuildOperation.MakeLeader)
        throw new Exception("ClientGuildOperation");
    byte[] inviteResponse = Bits(w => w.Write(true));
    if (!ReadClient<W.Guild.ClientGuildInviteResponse>(inviteResponse).Accepted)
        throw new Exception("ClientGuildInviteResponse");
    byte[] holomark = Bits(w => { w.Write(true); w.Write(false); w.Write(true); w.Write(true); });
    var holomarkRead = ReadClient<W.Guild.ClientGuildHolomarkUpdate>(holomark);
    if (!holomarkRead.LeftHidden || holomarkRead.RightHidden || !holomarkRead.BackHidden || !holomarkRead.DistanceNear)
        throw new Exception("ClientGuildHolomarkUpdate");

    // Every value set, those NexusForever never sets included, to check where each goes.
    W.Guild.GuildStandard Standard() => new()
    {
        BackgroundIcon = new() { GuildStandardPartId = 4, DyeColorRampId1 = 1, DyeColorRampId2 = 2, DyeColorRampId3 = 3 },
        ForegroundIcon = new() { GuildStandardPartId = 105, DyeColorRampId1 = 16383 },
        ScanLines = new() { GuildStandardPartId = 200, DyeColorRampId1 = 9, DyeColorRampId2 = 8, DyeColorRampId3 = 7 }
    };
    W.Guild.GuildData Data()
    {
        var data = new W.Guild.GuildData
        {
            GuildId = 0x1122334455667788, GuildName = "Les Étoiles", Flags = GS.Guild.GuildFlag.Taxes | GS.Guild.GuildFlag.Recruiting, Type = GS.Guild.GuildType.Guild,
            Ranks =
            [
                new W.Guild.GuildRank { RankName = "Maître", PermissionMask = (GS.Guild.GuildRankPermission)0xFFFFFFFE, BankWithdrawalPermissions = ulong.MaxValue, MoneyWithdrawalLimit = ulong.MaxValue, RepairLimit = ulong.MaxValue },
                new W.Guild.GuildRank { RankName = "Conseil", PermissionMask = (GS.Guild.GuildRankPermission)0x1BC0, BankWithdrawalPermissions = 1, MoneyWithdrawalLimit = 2, RepairLimit = 3 },
                new W.Guild.GuildRank(), new W.Guild.GuildRank(), new W.Guild.GuildRank(), new W.Guild.GuildRank(), new W.Guild.GuildRank(), new W.Guild.GuildRank(), new W.Guild.GuildRank(),
                new W.Guild.GuildRank { RankName = "Membre", PermissionMask = (GS.Guild.GuildRankPermission)0x800 }
            ],
            GuildStandard = Standard(), MemberCount = 2, OnlineMemberCount = 1, Influence = 3, BonusInfluenceRemaining = 4, Money = 0x0102030405060708, WarCoins = 5,
            BankTabCount = 6, BankTabNames = ["Un", "", "", "", "", "", "", "", "", "Dix"],
            ActivePerks = [new W.Guild.GuildData.ActivePerk { Perk = (GS.Guild.GuildPerk)0x3ABC, EndTime = 1.5f }],
            GuildInfo = new W.Guild.GuildData.Info
            {
                MessageOfTheDay = "Bienvenue !", GuildInfo = "Une guilde.", QueueState = GS.Guild.GuildQueueState.InBattle,
                PvPRatings = new W.Guild.GuildData.Info.PvPRating { Wins = 1, Losses = 2, Draws = 3, Rating = 4, PvpSeason = 5, KFactor = 6 },
                GuildCreationDateInDays = -12.25f
            }
        };
        data.UnlockedPerks.SetBit(0, true);
        data.UnlockedPerks.SetBit(9, true);
        data.UnlockedPerks.SetBit(127, true);
        return data;
    }
    W.Guild.GuildMember Member(ulong id, string name, uint rank) => new()
    {
        PlayerIdentity = Id(id), Rank = rank, Name = name, Sex = GS.Entity.Sex.Female, Class = GS.Entity.Class.Medic, Path = GS.PlayerPath.Path.Explorer,
        Level = 50, LastLogoutTimeDays = -2.5f, PvpWins = 1, PvpLosses = 2, PvpDraws = 3, Note = "Note", RecruitmentAvailability = 2, CommunityReservedPlotIndex = 4
    };
    var withdrawals = new W.Guild.GuildWithdrawlInfo { BankMoneyWithdrawnToday = 7, BankTabWithdrawCount = [1, 2, 3, 4, 5, 6, 7, 8, 9, 10], BankRepairMoneyToday = 8 };
    // NexusForever starts with ten empty slots (nulls): an empty list writes ten default ranks.
    var plain = new W.Guild.GuildData { GuildId = 9, GuildName = "Cercle", Type = GS.Guild.GuildType.Circle, Ranks = [] };
    var init = new W.Guild.ServerGuildInit { ShowNameplateIndex = 1 };
    init.Guilds.Add(Data()); init.Self.Add(Member(40, "Étoile", 0)); init.BankWithdrawlInfo.Add(withdrawals);
    init.Guilds.Add(plain); init.Self.Add(new W.Guild.GuildMember { PlayerIdentity = Id(40), Rank = 9, Name = "Étoile", Note = "" }); init.BankWithdrawlInfo.Add(new W.Guild.GuildWithdrawlInfo());
    var roster = new W.Guild.ServerGuildRoster { GuildIdentity = Id(0x1122334455667788), GuildMembers = [Member(40, "Étoile", 0), Member(41, "B", 9)], Done = true };

    root["world_guild"] = new JsonObject
    {
        ["client_register"] = Hex(register),
        ["client_operation"] = Hex(operation),
        ["client_invite_response"] = Hex(inviteResponse),
        ["client_holomark_update"] = Hex(holomark),
        ["init"] = Hex(Bits(init.Write)),
        ["init_empty"] = Hex(Bits(new W.Guild.ServerGuildInit().Write)),
        ["join"] = Hex(Bits(new W.Guild.ServerGuildJoin { GuildData = Data(), Self = Member(40, "Étoile", 0), WithdrawlInfo = withdrawals, DisplayThisGuildNameplate = false }.Write)),
        ["roster"] = Hex(Bits(roster.Write)),
        ["result"] = Hex(Bits(new W.Guild.ServerGuildResult { GuildIdentity = Id(9), ReferenceId = 3, TargetName = "Étoile", Result = GS.Guild.GuildResult.InviteSent }.Write)),
        ["remove"] = Hex(Bits(new W.Guild.ServerGuildRemove { GuildIdentity = Id(9) }.Write)),
        ["member_remove"] = Hex(Bits(new W.Guild.ServerGuildMemberRemove { GuildIdentity = Id(9), MemberToRemove = Id(41), MemberCount = 2, OnlineMemberCount = 1 }.Write)),
        ["member_change"] = Hex(Bits(new W.Guild.ServerGuildMemberChange { GuildIdentity = Id(9), GuildMember = Member(41, "B", 9), MemberCount = 3, OnlineMemberCount = 2 }.Write)),
        ["rank_change"] = Hex(Bits(new W.Guild.ServerGuildRankChange { GuildIdentity = Id(9), Ranks = [new W.Guild.GuildRank { RankName = "Maître", PermissionMask = (GS.Guild.GuildRankPermission)0xFFFFFFFE }] }.Write)),
        ["flags_update"] = Hex(Bits(new W.Guild.ServerGuildFlagsUpdate { GuildIdentity = Id(9), Flags = GS.Guild.GuildFlag.Taxes | GS.Guild.GuildFlag.CommunityPrivate }.Write)),
        ["invite"] = Hex(Bits(new W.Guild.ServerGuildInvite { InviterName = "Étoile", GuildName = "Les Étoiles", Flags = GS.Guild.GuildFlag.Recruiting, GuildType = GS.Guild.GuildType.WarParty, Unused = 0x0102030405060708 }.Write)),
        ["motd_update"] = Hex(Bits(new W.Guild.ServerGuildMotdUpdate { GuildIdentity = Id(9), MessageOfTheDay = "Bienvenue !" }.Write)),
        ["info_message_update"] = Hex(Bits(new W.Guild.ServerGuildInfoMessageUpdate { GuildIdentity = Id(9), InfoMessage = "Une guilde." }.Write)),
        ["unit_nameplate_changed"] = Hex(Bits(new W.Guild.ServerUnitGuildNameplateChanged { UnitId = 0x1234, GuildName = "Les Étoiles", GuildType = GS.Guild.GuildType.ArenaTeam5v5 }.Write)),
        ["unit_nameplate_none"] = Hex(Bits(new W.Guild.ServerUnitGuildNameplateChanged { UnitId = 0x1234, GuildName = "", GuildType = GS.Guild.GuildType.None }.Write)),
        ["unit_member_of_guild_change"] = Hex(Bits(new W.Guild.ServerUnitMemberOfGuildChange { UnitId = 0x1234, GuildIds = [9, 0x1122334455667788] }.Write)),
    };
}

// ---------------------------------------------------------------- world server: mail (phase 5 step 5)
{
    T ReadClient<T>(byte[] data) where T : IReadable, new()
    {
        var message = new T();
        using var reader = new GamePacketReader(new MemoryStream(data));
        message.Read(reader);
        return message;
    }

    byte[] send = Bits(w =>
    {
        w.WriteStringWide("Étoile"); w.WriteStringWide("StarCore"); w.WriteStringWide("Un colis"); w.WriteStringWide("Pour toi.\nÀ bientôt !");
        w.Write(0x0102030405060708ul); w.Write(0x1112131415161718ul); w.Write(2u, 2u); w.Write(0x1234u);
        for (ulong i = 0ul; i < 10ul; i++) w.Write(i == 4ul ? 0ul : 0x1000000000000000ul + i);
    });
    var sendRead = ReadClient<W.Mail.ClientMailSend>(send);
    if (sendRead.Name != "Étoile" || sendRead.Realm != "StarCore" || sendRead.Subject != "Un colis" || sendRead.Message != "Pour toi.\nÀ bientôt !"
        || sendRead.CreditsSent != 0x0102030405060708ul || sendRead.CashOnDeliveryAmount != 0x1112131415161718ul
        || sendRead.DeliverySpeed != GS.Mail.DeliverySpeed.Day || sendRead.MailboxUnitId != 0x1234u || sendRead.Items.Count != 10
        || sendRead.Items[4] != 0ul || sendRead.Items[9] != 0x1000000000000009ul)
        throw new Exception("ClientMailSend");
    byte[] list = Bits(w => { w.Write(2u); w.Write(9ul); w.Write(0x1122334455667788ul); });
    if (!ReadClient<W.Mail.ClientMailDelete>(list).MailList.SequenceEqual([9ul, 0x1122334455667788ul]))
        throw new Exception("ClientMailDelete");
    if (!ReadClient<W.Mail.ClientMailOpen>(list).MailList.SequenceEqual([9ul, 0x1122334455667788ul]))
        throw new Exception("ClientMailOpen");
    byte[] mailAndBox = Bits(w => { w.Write(0x1122334455667788ul); w.Write(0x1234u); });
    var payRead = ReadClient<W.Mail.ClientMailPayCod>(mailAndBox);
    if (payRead.MailId != 0x1122334455667788ul || payRead.MailboxUnitId != 0x1234u)
        throw new Exception("ClientMailPayCod");
    var cashRead = ReadClient<W.Mail.ClientMailTakeCash>(mailAndBox);
    if (cashRead.MailId != 0x1122334455667788ul || cashRead.MailboxUnitId != 0x1234u)
        throw new Exception("ClientMailTakeCash");
    byte[] returned = Bits(w => w.Write(0x1122334455667788ul));
    if (ReadClient<W.Mail.ClientMailReturn>(returned).MailId != 0x1122334455667788ul)
        throw new Exception("ClientMailReturn");
    byte[] takeAll = Bits(w => { w.Write(2u); w.Write(9ul); w.Write(0x1122334455667788ul); w.Write(0x1234u); });
    var takeAllRead = ReadClient<W.Mail.ClientMailTakeAllFromSelection>(takeAll);
    if (!takeAllRead.MailList.SequenceEqual([9ul, 0x1122334455667788ul]) || takeAllRead.MailboxUnitId != 0x1234u)
        throw new Exception("ClientMailTakeAllFromSelection");
    byte[] takeAttachment = Bits(w => { w.Write(0x1122334455667788ul); w.Write(3u); w.Write(0x1234u); });
    var takeRead = ReadClient<W.Mail.ClientMailTakeAttachment>(takeAttachment);
    if (takeRead.MailId != 0x1122334455667788ul || takeRead.Index != 3u || takeRead.MailboxUnitId != 0x1234u)
        throw new Exception("ClientMailTakeAttachment");

    // Every value set, those NexusForever never sets included, to check where each goes.
    var available = new W.Mail.ServerMailAvailable
    {
        NewMail = true,
        MailList =
        [
            new W.Mail.ServerMailAvailable.Mail
            {
                MailId = 0x1122334455667788, SenderType = GS.Mail.SenderType.Player, ContentType = GS.Mail.ContentType.PlayerMessage, Subject = "Un colis", Message = "Pour toi.",
                CurrencySentType = 1, CurrencySentAmount = 0x0102030405060708, CostOnDeliveryAmount = 9, ExpiryTimeInDays = 29.5f,
                Flags = GS.Mail.MailFlag.IsRead | GS.Mail.MailFlag.NotReturnable, Sender = new W.Shared.Identity { RealmId = 1, Id = 40 },
                Attachments =
                [
                    new W.Mail.ServerMailAvailable.Attachment
                    {
                        Item2Id = 200001, StackCount = 3, Charges = 2, ItemRandomCircuitData = 0x2122232425262728, ItemRandomGlyphData = 0x31323334, ThresholdData = 0x4142434445464748,
                        Unknown7 = 99999, Item2IdMicrochip = [1, 2, 3, 4, 5], Item2IdGlyph = [6, 7, 8, 9, 10, 11, 12, 13]
                    },
                    new W.Mail.ServerMailAvailable.Attachment { Item2Id = 28, StackCount = 1 }
                ]
            },
            new W.Mail.ServerMailAvailable.Mail
            {
                MailId = 10, SenderType = GS.Mail.SenderType.Creature, ContentType = GS.Mail.ContentType.AccountItem, Subject = "", Message = "",
                SubjectStringId = 1234567, BodyStringId = 7654, FromCreatureId = 65432, ExpiryTimeInDays = 30f
            }
        ]
    };

    root["world_mail"] = new JsonObject
    {
        ["client_send"] = Hex(send),
        ["client_mail_list"] = Hex(list),
        ["client_mail_and_box"] = Hex(mailAndBox),
        ["client_return"] = Hex(returned),
        ["client_take_all"] = Hex(takeAll),
        ["client_take_attachment"] = Hex(takeAttachment),
        ["available"] = Hex(Bits(available.Write)),
        ["available_old"] = Hex(Bits(new W.Mail.ServerMailAvailable { NewMail = false }.Write)),
        ["result"] = Hex(Bits(new W.Mail.ServerMailResult { Action = 3, MailId = 0x1122334455667788, Result = WStatic.GenericError.MailInsufficientFunds }.Write)),
        ["take_attachment"] = Hex(Bits(new W.Mail.ServerMailTakeAttachment { MailId = 0x1122334455667788, Result = WStatic.GenericError.ItemInventoryFull, Index = 3 }.Write)),
        ["unavailable"] = Hex(Bits(new W.Mail.ServerMailUnavailable { MailId = 0x1122334455667788 }.Write)),
    };
}

// ---------------------------------------------------------------- password provider (account creation)
{
    byte[] s = Pattern(16, 17, 3);
    root["verifier_signed_bytes"] = Hex(Srp6Provider.GenerateVerifier(s, "joueur@starhome.local", "MotDePasse123"));
}

string json = root.ToJsonString(new JsonSerializerOptions { WriteIndented = true, Encoder = System.Text.Encodings.Web.JavaScriptEncoder.UnsafeRelaxedJsonEscaping });
File.WriteAllText(args.Length > 0 ? args[0] : "nexusforever-vectors.json", json + "\n", new UTF8Encoding(false));
Console.WriteLine("ok");
