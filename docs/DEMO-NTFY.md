# Demo: a wake through stock ntfy

An encrypted `test` push from CollieSocket goes through an unmodified ntfy server and the ntfy Android app and is
accepted by Collie IM. A tampered copy and a replayed copy are rejected with no side effect. No Signal account and
no public server were used: the account is synthetic and every server ran on the test machine.

## Versions

| Part | Version |
| --- | --- |
| CollieSocket | `5a2f0cc` (`main`), debug build |
| Collie IM | `ee12391` on `main` (merge of PR #93; same tree as `db14151`), `prodWebsite` debug build |
| ntfy server | 2.37.2 linux amd64, stock, unmodified |
| ntfy Android | 1.25.2 F-Droid debug build (`io.heckel.ntfy.debug`), instant delivery (JSON stream) |
| Emulator | Android Emulator 37.2.13, API 35 `google_apis` x86_64 image rev 9, `-no-window -no-audio` |

The endpoint is plain `http://10.0.2.2:<port>/up<topic>?up=1`, so CollieSocket's `allowed_endpoints` names that
origin (`http://10.0.2.2:13587`). That is acceptable only for this local test; real use needs https.

## What is real and what is test scaffolding

Real: the ntfy server and app; Collie IM registers through the UnifiedPush connector, so the endpoint and the
`p256dh`/`auth` keys come from ntfy's registration; Collie IM's enrollment export; CollieSocket's import and push;
the receiver in the app.

Scaffolding: `integration/demo-ntfy/NtfyRealChainTest.kt` is an instrumentation test (not app code). The app cannot
be started signed in without a Signal account, so the test runs the app under the test rule's synthetic account,
calls `UnifiedPush.saveDistributor` and `registerApp` for ntfy, waits for the real endpoint, runs the real export,
and writes the app state to a file each second. Copy it to
`app/src/androidTest/java/im/molly/unifiedpush/receiver/` in Collie IM and build `:app:assembleProdWebsiteDebugAndroidTest`.

CollieSocket runs on the host, but the endpoint host is `10.0.2.2`, which only exists for the emulator. The script
runs CollieSocket in a private network namespace (`unshare -rn`) where `10.0.2.2:13587` is a `socat` bridge over a
unix socket to the host's ntfy on `127.0.0.1:13587`. CollieSocket is unchanged.

## Commands

```sh
# ntfy server (config: listen 127.0.0.1:13587, base-url http://10.0.2.2:13587)
ntfy serve -c server.yml
# emulator
avdmanager create avd -n collie-ntfy -k 'system-images;android-35;google_apis;x86_64' -d pixel_6
emulator -avd collie-ntfy -port 5560 -no-window -no-audio -no-snapshot -no-boot-anim -gpu swiftshader_indirect
adb -s emulator-5560 install -g ntfy-1.25.2-fdroid-debug.apk app-prod-website-debug.apk app-prod-website-debug-androidTest.apk
# ntfy app: default server and instant delivery (shared_prefs/MainPreferences.xml, written with run-as)
#   DefaultBaseURL=http://10.0.2.2:13587  ConnectionProtocol=jsonhttp
adb -s emulator-5560 shell dumpsys deviceidle whitelist +io.heckel.ntfy.debug
adb -s emulator-5560 shell pm grant io.heckel.ntfy.debug android.permission.POST_NOTIFICATIONS
# CollieSocket
cargo build            # in colliesocket at 5a2f0cc
# the demo
W=<scratch dir> SOCKET_BIN=<target>/debug/mollysocket integration/demo-ntfy/run.sh
```

`run.sh` starts the instrumentation test, pulls the enrollment file, then inside the namespace runs
`mollysocket migrate`, `enrollment import --file`, `push test <account>` and `push drain --once`. It then reads the
message back from ntfy, posts a copy with one ciphertext byte flipped (byte 200) to the same topic, posts the
original body again, and prints the app log and state.

## Observed (2026-11-11)

CollieSocket accepted the import and sent the push:

```
{"enrollment_version":1,"instance":"default",...,"status":"accepted","subscription_epoch":1}
{"event_id":"...","queued":true}
{"processed":true}
```

ntfy stored it as a binary message. The body survived: 4096 bytes after decoding, what CollieSocket sends:

```
{'id': '1aFzGHDEVwHm', 'time': 1794409548, 'event': 'message', 'encoding': 'base64', 'decoded_bytes': 4096}
```

The ntfy app received it and handed it to Collie IM through the connector, which decrypted it and the receiver
accepted it (topic and token are random per run):

```
16:05:45.176 NtfyUpBroadcastRecv: Adding subscription with for app im.collie.app ... instant=true
16:05:45.221 UnifiedPushReceiver: onNewEndpoint(default)
16:05:48.492 NtfySubscriberService: [http://10.0.2.2:13587/upUe23LH88hWry] Received notification: Notification(id=1aFzGHDEVwHm ...
16:05:48.543 UnifiedPushReceiver: Encrypted push: ACCEPT_TEST
```

State after: `lastReceivedTime=1794409548543 replaySeen=1 enrollmentEpoch=1 pendingEpoch=0` (the first accepted event
also promoted the pending enrollment).

Tampered copy (one byte flipped), posted to the same topic: ntfy answered 200 and delivered it, and the app rejected it:

```
16:05:54.761 NtfySubscriberService: ... Received notification: Notification(id=f3sb2H8mCwKD ...
16:05:54.907 UnifiedPush: Could not decrypt message, trying with plain text. Cause: ...BAD_DECRYPT
16:05:54.909 UnifiedPushReceiver: Encrypted push: DROP_NOT_DECRYPTED
```

Replay of the original body:

```
16:06:00.843 UnifiedPushReceiver: Encrypted push: DROP_DUPLICATE
```

State after both was identical to the state before them (same `lastReceivedTime`, `replaySeen=1`, same epochs,
`statusCode=null`), so neither had a side effect. The run was repeated three times with the same result.

## Findings

No defect in the chain. The ntfy app converts the base64 body back to raw bytes before the connector sees it
(otherwise the 4096-byte ciphertext would not have decrypted). CollieSocket prints no line when it posts; the
evidence that ntfy received it is `{"processed":true}` plus the stored message above.
