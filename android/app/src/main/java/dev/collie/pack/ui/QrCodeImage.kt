package dev.collie.pack.ui

import android.graphics.Bitmap
import android.graphics.Color as AndroidColor
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.aspectRatio
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.safeDrawingPadding
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.Button
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.FilterQuality
import androidx.compose.ui.graphics.ImageBitmap
import androidx.compose.ui.graphics.asImageBitmap
import androidx.compose.ui.platform.LocalView
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.IntOffset
import androidx.compose.ui.unit.IntSize
import androidx.compose.ui.unit.dp
import androidx.compose.ui.window.Dialog
import androidx.compose.ui.window.DialogProperties
import androidx.compose.ui.window.DialogWindowProvider
import com.google.zxing.BarcodeFormat
import com.google.zxing.EncodeHintType
import com.google.zxing.common.BitMatrix
import com.google.zxing.qrcode.QRCodeWriter
import com.google.zxing.qrcode.decoder.ErrorCorrectionLevel

object QrCodeGenerator {
    /** One matrix cell per module. Low error correction keeps the modules large; a screen has no damage to repair. */
    fun encodeMatrix(content: String): BitMatrix = QRCodeWriter().encode(
        content,
        BarcodeFormat.QR_CODE,
        0,
        0,
        mapOf(
            EncodeHintType.ERROR_CORRECTION to ErrorCorrectionLevel.L,
            EncodeHintType.MARGIN to 4,
            EncodeHintType.CHARACTER_SET to "UTF-8",
        ),
    )

    fun renderImageBitmap(content: String): ImageBitmap {
        val matrix = encodeMatrix(content)
        val pixels = IntArray(matrix.width * matrix.height) { i ->
            if (matrix.get(i % matrix.width, i / matrix.width)) AndroidColor.BLACK else AndroidColor.WHITE
        }
        return Bitmap.createBitmap(pixels, matrix.width, matrix.height, Bitmap.Config.ARGB_8888).asImageBitmap()
    }
}

/** A code that opens at full screen size when tapped. It stays dark on light in both themes. */
@Composable
fun QrCodeImage(content: String, contentDescription: String, modifier: Modifier = Modifier) {
    val bitmap = remember(content) { runCatching { QrCodeGenerator.renderImageBitmap(content) }.getOrNull() }
    if (bitmap == null) {
        Text(
            text = tr("This QR code could not be drawn. Copy the pairing offer instead."),
            style = MaterialTheme.typography.bodyMedium,
            color = MaterialTheme.colorScheme.error,
            modifier = modifier,
        )
        return
    }
    var enlarged by remember { mutableStateOf(false) }
    Column(modifier, horizontalAlignment = Alignment.CenterHorizontally) {
        QrModules(
            bitmap = bitmap,
            contentDescription = contentDescription,
            modifier = Modifier
                .fillMaxWidth()
                .aspectRatio(1f)
                .clip(RoundedCornerShape(12.dp))
                .background(Color.White)
                .clickable(onClickLabel = PackText.Pairing.enlarge, role = Role.Button) { enlarged = true },
        )
        SecondaryButton(PackText.Pairing.enlarge, onClick = { enlarged = true }, modifier = Modifier.padding(top = 8.dp))
    }
    if (enlarged) LargeQrCode(bitmap, contentDescription, onClose = { enlarged = false })
}

@Composable
private fun QrModules(bitmap: ImageBitmap, contentDescription: String, modifier: Modifier) {
    Canvas(modifier.semantics { this.contentDescription = contentDescription }) {
        // Whole pixels per module. Uneven modules are what makes a dense code hard to scan.
        val scale = (minOf(size.width, size.height) / bitmap.width).toInt().coerceAtLeast(1)
        val side = bitmap.width * scale
        drawImage(
            image = bitmap,
            dstOffset = IntOffset((size.width.toInt() - side) / 2, (size.height.toInt() - side) / 2),
            dstSize = IntSize(side, side),
            filterQuality = FilterQuality.None,
        )
    }
}

@Composable
private fun LargeQrCode(bitmap: ImageBitmap, contentDescription: String, onClose: () -> Unit) {
    Dialog(onDismissRequest = onClose, properties = DialogProperties(usePlatformDefaultWidth = false, decorFitsSystemWindows = false)) {
        val window = (LocalView.current.parent as? DialogWindowProvider)?.window
        LaunchedEffect(window) {
            window?.attributes = window?.attributes?.apply { screenBrightness = 1f }
        }
        Column(
            modifier = Modifier
                .fillMaxSize()
                .background(Color.White)
                .safeDrawingPadding(),
            horizontalAlignment = Alignment.CenterHorizontally,
        ) {
            Box(Modifier.weight(1f).fillMaxWidth(), contentAlignment = Alignment.Center) {
                QrModules(bitmap, contentDescription, Modifier.fillMaxSize().clickable(onClickLabel = tr("Close"), onClick = onClose))
            }
            Button(onClick = onClose, modifier = Modifier.padding(16.dp)) { Text(tr("Close")) }
        }
    }
}
