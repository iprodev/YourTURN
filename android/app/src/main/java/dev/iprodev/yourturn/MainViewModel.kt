package dev.iprodev.yourturn

import android.app.Application
import androidx.lifecycle.AndroidViewModel
import androidx.lifecycle.viewModelScope
import dev.iprodev.yourturn.ui.AppState

/**
 * Holds the UI state, so turning the phone or switching between light and
 * dark keeps the open page, the yourfile.here sheet and unsaved input.
 */
class MainViewModel(app: Application) : AndroidViewModel(app) {
    val state = AppState(app, viewModelScope)
}
