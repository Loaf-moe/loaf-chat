# MSCs

Every MSC the apps use, whether the homeserver must support it, and the
feature that brought it in. Each feature's spec adds its rows.

| MSC | What for | Homeserver | Feature |
|---|---|---|---|
| MSC4186 (Simplified Sliding Sync) | Sync and the room list: `SyncService` and `RoomListService` run on it | Required | Sync and the channel list |
| MSC3417 (call rooms) | A room of type `org.matrix.msc3417.call` is a voice channel | Not required | Voice channels |
| MSC4143 (MatrixRTC), with MSC3401's call member event | Who is in a call; this device's membership; which call backend the homeserver has | Must advertise a backend to join; not required to see who is in a call | Voice channels |
| MSC4195 (LiveKit transport) | The call backend: a LiveKit SFU and its token service | Its deployment must run both | Joining a call |
| MSC4140 (delayed events) | Leaving the call when the app dies | Not required | Joining a call |
