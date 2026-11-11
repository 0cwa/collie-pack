package im.molly.unifiedpush.receiver

import android.content.Context
import androidx.test.ext.junit.runners.AndroidJUnit4
import androidx.test.platform.app.InstrumentationRegistry
import im.molly.unifiedpush.enrollment.EnrollmentExporter
import im.molly.unifiedpush.model.MollySocketDevice
import org.junit.Assert.assertNotNull
import org.junit.Assume.assumeTrue
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith
import org.thoughtcrime.securesms.keyvalue.SignalStore
import org.thoughtcrime.securesms.testing.SignalActivityRule
import org.unifiedpush.android.connector.UnifiedPush
import java.io.File

/**
 * Demo harness (not part of the app): registers through the real connector with the installed distributor
 * (argument `distributor`), exports the enrollment, then idles while the host sends real pushes. The app state is
 * written to state.txt every second so the host can check side effects.
 */
@RunWith(AndroidJUnit4::class)
class NtfyRealChainTest {
  @get:Rule
  val harness = SignalActivityRule(othersCount = 0)

  private val args = InstrumentationRegistry.getArguments()
  private val context: Context = InstrumentationRegistry.getInstrumentation().targetContext

  @Test
  fun registerWithDistributorAndWait() {
    val distributor = args.getString("distributor")
    assumeTrue(distributor != null)
    val values = SignalStore.unifiedpush
    val dir = context.getExternalFilesDir(null)!!
    dir.listFiles()?.forEach { it.delete() }
    values.device = MollySocketDevice(deviceId = 2, password = "SYNTHETIC-NOT-A-SIGNAL-CREDENTIAL")
    values.enabled = true
    values.enrollmentEpoch = 0
    values.pendingEnrollmentEpoch = 0
    values.replayState = null
    values.lastReceivedTime = 0
    values.endpoint = null
    LockedPushState.setEncryptedEnrollment(context, false)

    UnifiedPush.saveDistributor(context, distributor!!)
    UnifiedPush.registerApp(context)

    val deadline = System.currentTimeMillis() + 120_000
    while (values.endpoint == null && System.currentTimeMillis() < deadline) Thread.sleep(250)
    assertNotNull("no endpoint from the distributor", values.endpoint)
    assertNotNull("no p256dh from the distributor", values.endpointP256dh)
    Thread.sleep(2000)
    EnrollmentExporter.export(context, null) { true }
    File(dir, "ready.txt").writeText("ready")

    val end = System.currentTimeMillis() + 600_000
    while (!File(dir, "stop.txt").exists() && System.currentTimeMillis() < end) {
      val seen = EncryptedPush.ReplayState.parse(values.replayState)?.seen?.size
      File(dir, "state.txt").writeText(
        "lastReceivedTime=${values.lastReceivedTime} replaySeen=$seen enrollmentEpoch=${values.enrollmentEpoch} " +
          "pendingEpoch=${values.pendingEnrollmentEpoch} statusCode=${values.statusCode} endpoint=${values.endpoint}\n"
      )
      Thread.sleep(1000)
    }
  }
}
