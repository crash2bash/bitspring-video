package app.bitspring.video

import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.interaction.MutableInteractionSource
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxScope
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.BasicText
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.focus.onFocusChanged
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.Shape
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp

// The player's colours, the same on every system. Colour means one thing: what became of the
// signal. Brass: it reaches the screen (or the speakers) as it was made. Violet: it is being
// changed to fit. Everything that can be pressed is porcelain, and on a television the thing
// the remote is on is porcelain all through, its words in slate.
object Ink {
    val porcelain = Color(0xFFE8EDEA)
    val brass = Color(0xFFC9A45C)
    val violet = Color(0xFF8C7AE6)
    val alarm = Color(0xFFE5625E)
    val slate = Color(0xFF121D23)

    /** Secondary text: dimmed porcelain, so it holds up over any picture. */
    val quiet = porcelain.copy(alpha = 0.66f)

    /** The ground of the screen where no picture is. */
    val ground = Color(0xFF0B1418)

    fun of(treatment: Treatment?): Color = when (treatment) {
        Treatment.AsMade -> brass
        Treatment.Changed -> violet
        null -> porcelain
    }
}

// Five sizes, each about a quarter larger than the one before, read from across a room.
object Type {
    private val base = TextStyle(color = Ink.porcelain, fontWeight = FontWeight.Normal)
    val small = base.copy(fontSize = 13.sp, lineHeight = 18.sp)
    val body = base.copy(fontSize = 16.sp, lineHeight = 22.sp)
    val row = base.copy(fontSize = 20.sp, lineHeight = 26.sp, fontWeight = FontWeight.Medium)
    val title = base.copy(fontSize = 28.sp, lineHeight = 34.sp, fontWeight = FontWeight.Medium)
    val figures = base.copy(fontSize = 44.sp, lineHeight = 48.sp, fontWeight = FontWeight.Light, fontFeatureSettings = "tnum")

    /** Figures that stand still as they count: every digit as wide as every other. */
    fun TextStyle.counting(): TextStyle = copy(fontFeatureSettings = "tnum")
}

/** One line of text, cut short with an ellipsis when there is no room for it. */
@Composable
fun Line(text: String, style: TextStyle, modifier: Modifier = Modifier, color: Color = style.color) {
    BasicText(text, modifier, style.copy(color = color), maxLines = 1, overflow = TextOverflow.Ellipsis)
}

val Pill: Shape = RoundedCornerShape(percent = 50)
val Rounded: Shape = RoundedCornerShape(14.dp)
val PanelShape: Shape = RoundedCornerShape(24.dp)

/**
 * The one glass there is: slate that the picture shows through a little, with a thin
 * porcelain edge. (The picture is drawn by the device's decoder in a window of its own,
 * which nothing above it can blur.)
 */
fun Modifier.glass(shape: Shape): Modifier = this
    .clip(shape)
    .background(Ink.slate.copy(alpha = 0.93f))
    .border(1.dp, Ink.porcelain.copy(alpha = 0.14f), shape)

/**
 * Something the remote can be on and press. While it is, it is porcelain all through, and
 * [content] is told so, to draw its words in slate.
 */
@Composable
fun Pressable(
    onPress: () -> Unit,
    modifier: Modifier = Modifier,
    shape: Shape = Rounded,
    resting: Color = Color.Transparent,
    align: Alignment = Alignment.CenterStart,
    content: @Composable BoxScope.(on: Boolean) -> Unit,
) {
    var on by remember { mutableStateOf(false) }
    val source = remember { MutableInteractionSource() }
    Box(
        modifier
            .onFocusChanged { on = it.isFocused }
            .clip(shape)
            .background(if (on) Ink.porcelain else resting)
            .clickable(source, indication = null, onClick = onPress),
        contentAlignment = align,
    ) {
        content(on)
    }
}
