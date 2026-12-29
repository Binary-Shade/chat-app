package exact.local.bump

import android.app.Activity
import android.app.Application
import android.hardware.Sensor
import android.hardware.SensorEvent
import android.hardware.SensorEventListener
import android.hardware.SensorManager
import android.os.Bundle
import android.os.Handler
import android.os.Looper
import android.view.HapticFeedbackConstants
import exact.android.ExactModule
import exact.android.ExactModuleContext
import kotlin.coroutines.Continuation
import kotlin.coroutines.resume
import kotlin.coroutines.suspendCoroutine
import kotlin.math.sqrt

// A tap between two phones is one short, sharp jolt, in m/s² without gravity.
// Raise these if ordinary handling sets it off; lower them if a tap is missed.
private const val JOLT = 8f
private const val SHARPNESS = 6f
private const val QUIET_NS = 1_200_000_000L

fun exactModule(context: ExactModuleContext): ExactModule = object : ExactModule(context) {}

// Counts jolts while a screen is listening and the app is in front.
suspend fun bumps(context: ExactModuleContext, emit: suspend (Bump) -> Unit): Bump {
    suspendCoroutine { ready -> Handler(Looper.getMainLooper()).post { ready.resume(Unit) } }
    val none = Bump(0.0, false)
    val owner = context.androidContext as? Activity ?: return none
    val manager = owner.getSystemService(SensorManager::class.java)
    val sensor = manager?.getDefaultSensor(Sensor.TYPE_LINEAR_ACCELERATION)
    if (manager == null || sensor == null) return none.also { emit(it) }

    var waiting: Continuation<Unit>? = null
    var count = 0
    var open = true
    fun wake() {
        val next = waiting
        waiting = null
        next?.resume(Unit)
    }

    val listener = object : SensorEventListener, Application.ActivityLifecycleCallbacks {
        private var active = false
        private val last = FloatArray(3)
        private var quietUntil = 0L

        override fun onSensorChanged(event: SensorEvent) {
            val (x, y, z) = event.values
            val strength = sqrt(x * x + y * y + z * z)
            val dx = x - last[0]
            val dy = y - last[1]
            val dz = z - last[2]
            val change = sqrt(dx * dx + dy * dy + dz * dz)
            event.values.copyInto(last, 0, 0, 3)
            if (strength < JOLT || change < SHARPNESS || event.timestamp < quietUntil) return
            quietUntil = event.timestamp + QUIET_NS
            owner.window.decorView.performHapticFeedback(HapticFeedbackConstants.LONG_PRESS)
            count += 1
            wake()
        }

        override fun onActivityResumed(activity: Activity) {
            if (activity !== owner || active || !open) return
            active = manager.registerListener(this, sensor, SensorManager.SENSOR_DELAY_GAME)
        }

        override fun onActivityPaused(activity: Activity) {
            if (activity !== owner) return
            if (active) manager.unregisterListener(this)
            active = false
        }

        override fun onAccuracyChanged(sensor: Sensor, accuracy: Int) {}
        override fun onActivityCreated(activity: Activity, state: Bundle?) {}
        override fun onActivityStarted(activity: Activity) {}
        override fun onActivityStopped(activity: Activity) {}
        override fun onActivitySaveInstanceState(activity: Activity, state: Bundle) {}
        override fun onActivityDestroyed(activity: Activity) {}
    }
    owner.registerActivityLifecycleCallbacks(listener)
    try {
        context.onStop {
            open = false
            wake()
        }
        // The screen opens while the app is already in front.
        if (!context.stopped) listener.onActivityResumed(owner)
        var sent = -1
        while (open) {
            if (sent == count) {
                suspendCoroutine { waiting = it }
            } else {
                sent = count
                emit(Bump(sent.toDouble(), true))
            }
        }
    } finally {
        owner.unregisterActivityLifecycleCallbacks(listener)
        manager.unregisterListener(listener)
    }
    return Bump(count.toDouble(), true)
}
