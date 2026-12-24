# MX Creative Keypad: protocol

USB `046d:c354`, one HID interface, Logitech HID++ 2.0. All facts here were measured on one keypad
on 2026-12-24.

| Report | Size | Use |
|---|---|---|
| `0x11` | 20 | short messages |
| `0x13` | 32 | long messages: display answers and LCD key pushes. Byte 4 is a packet header |
| `0x14` | 4095 | pictures, only to the keypad |

Message: `report, 0xff, feature index, function << 4 | software id, data...`. An answer has the software
id of the question. Events have the id 0. We use `0x0d`; Logi was seen with `0x0a`.

**Two feature lists.** Feature `0x0000` at index 0 gives the index of a feature. Short messages ask the
first list, long messages the second list. The display (`0x19a1`) is only in the second list.

| Feature | Index | List | Use |
|---|---|---|---|
| `0x19a1` display | 2 | long | pictures, LCD keys, display state |
| `0x1b04` special keys | 11 | short | page buttons `0x01a1`, `0x01a2`; must be diverted |
| `0x8040` brightness | 15 | short | 1 to 100; 0 is said to reset the device |
| `0x0008` keep alive | 4 | short | function 1, time in ms, 500 to 10000 |

**Keep alive.** After the time ends, the keypad sends an event and the display state goes from `0xa0`
to `0xa1`. After power on, the keypad starts in
another state, and goes to `0xa0` after the first keep alive. Pictures that came before that event were not visible,
so send them again after it.

**Pictures** (function 2 of the display). Packet header byte: `0x20 | first << 7 | last << 6 | number`.
The data of all packets together:

```
01              display
00              0 = show at once, 1 = wait for the next message
nn              number of pictures
for each picture:
  00            JPEG
  x y w h       16 bits each, position on the 480x480 panel
  length        24 bits
  JPEG bytes
```

The keypad answers each packet: `header, status, pictures`. `pictures` is the number that this packet
completed; add them for all packets. Status `0xfb`: the screen was busy and the missing pictures are **lost**.
This happens when updates come faster than one each 33 ms. The number of keys in an update does not matter.

**Exclusive access: not proven.** When we open the keypad with the macOS "seize" option, two short tests saw
no message of the Logi service. But the service had just started, so maybe it did not use the keypad yet.
