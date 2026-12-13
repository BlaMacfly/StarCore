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

// ---------------------------------------------------------------- password provider (account creation)
{
    byte[] s = Pattern(16, 17, 3);
    root["verifier_signed_bytes"] = Hex(Srp6Provider.GenerateVerifier(s, "joueur@starhome.local", "MotDePasse123"));
}

string json = root.ToJsonString(new JsonSerializerOptions { WriteIndented = true, Encoder = System.Text.Encodings.Web.JavaScriptEncoder.UnsafeRelaxedJsonEscaping });
File.WriteAllText(args.Length > 0 ? args[0] : "nexusforever-vectors.json", json + "\n", new UTF8Encoding(false));
Console.WriteLine("ok");
