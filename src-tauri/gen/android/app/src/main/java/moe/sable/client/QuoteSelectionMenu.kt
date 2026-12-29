package moe.sable.client

import android.view.ActionMode
import android.view.Menu
import android.view.MenuItem
import android.view.View
import android.webkit.WebView
import org.json.JSONArray

class QuoteSelectionMenu {
  private var active: ActionMode? = null

  fun open(webView: WebView, mode: ActionMode) {
    if (mode.type != ActionMode.TYPE_FLOATING || !webView.hasFocus()) return
    active = mode
    webView.evaluateJavascript("window.__sableQuoteSelection?.()") { result ->
      if (active !== mode || result == "null") return@evaluateJavascript
      val labels = JSONArray(result)
      listOf("reply", "markdown").forEachIndexed { index, action ->
        mode.menu.add(Menu.NONE, View.generateViewId(), index, labels.getString(index)).apply {
          setShowAsAction(MenuItem.SHOW_AS_ACTION_ALWAYS)
          setOnMenuItemClickListener {
            webView.evaluateJavascript("window.__sableQuoteSelection?.('$action')") {
              if (active === mode) mode.finish()
            }
            true
          }
        }
      }
      mode.invalidate()
    }
  }

  fun close(mode: ActionMode) {
    if (active === mode) active = null
  }
}
