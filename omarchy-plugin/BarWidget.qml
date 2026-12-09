import QtQuick
import Quickshell
import Quickshell.Io
import qs.Commons
import qs.Commons as Commons
import qs.Ui

// Native Omarchy bar widget for OmaGlass.
// Reads ~/.config/omaglass/layout.json & ~/.local/state/omaglass/state.json via FileView
// and invokes ~/.local/bin/omaglass directly with argument arrays (never through a shell).
BarWidget {
  id: root
  moduleName: "lipchanskiy.omaglass"
  implicitWidth: button.implicitWidth
  implicitHeight: button.implicitHeight

  readonly property string home: Quickshell.env("HOME")
  readonly property string cliBin: home + "/.local/bin/omaglass"
  readonly property string configPath: home + "/.config/omaglass/layout.json"
  readonly property string statePath: home + "/.local/state/omaglass/state.json"

  property var layout: null
  property var runtime: null
  property bool popupOpen: false
  property string selectedId: ""

  readonly property var monitors: layout && layout.monitors ? layout.monitors : []
  readonly property string sessionMode: runtime && runtime.mode ? String(runtime.mode) : "idle"
  readonly property bool isRunning: sessionMode === "preview" || sessionMode === "glasses"
  readonly property bool hasOutputs: runtime && runtime.active_outputs ? runtime.active_outputs.length > 0 : false
  readonly property int activeCount: runtime && runtime.active_outputs ? runtime.active_outputs.length : 0
  readonly property real currentFps: runtime && runtime.fps ? Number(runtime.fps) : 0
  readonly property bool dofEnabled: layout ? layout.dof_enabled !== false : true
  readonly property bool autoStart: layout ? layout.auto_start_on_plug !== false : true
  readonly property bool autoArrange: layout ? layout.auto_arrange_arc !== false : true
  readonly property real globalElevation: layout && layout.global_elevation_deg !== undefined ? Number(layout.global_elevation_deg) : 0
  readonly property real globalDistance: layout && layout.global_distance_m !== undefined ? Number(layout.global_distance_m) : 2.2
  readonly property string activePreset: layout && layout.active_preset ? String(layout.active_preset) : "triple"

  readonly property var selectedMonitor: {
    if (!monitors || monitors.length === 0) return null
    for (var i = 0; i < monitors.length; i++) {
      if (monitors[i].id === selectedId) return monitors[i]
    }
    return monitors[0]
  }

  readonly property int selectedIndex: {
    if (!selectedMonitor || !monitors) return -1
    for (var i = 0; i < monitors.length; i++) {
      if (monitors[i].id === selectedMonitor.id) return i
    }
    return -1
  }

  function close() { popupOpen = false }
  function open() {
    popupOpen = true
    runCli(["status", "--json"])
  }

  function runCli(args) {
    Quickshell.execDetached([root.cliBin].concat(args))
  }

  function statusLine() {
    if (sessionMode === "glasses") {
      var model = runtime && runtime.glasses_model ? String(runtime.glasses_model) : "Rokid Max 2"
      return strings.t("status.glasses").arg(model).arg(Commons.I18n.formatNumber(Math.round(currentFps)))
    }
    if (sessionMode === "preview") {
      return strings.t("status.preview").arg(Commons.I18n.formatNumber(Math.round(currentFps)))
    }
    if (hasOutputs) {
      return strings.tn("status.virtual", activeCount).arg(Commons.I18n.formatNumber(activeCount))
    }
    return strings.t("status.idle")
  }

  Translations { id: strings; directory: Qt.resolvedUrl("i18n") }

  ShellIpc {
    target: "omaglass"
    function open(): void { root.open() }
    function close(): void { root.close() }
    function toggle(): void { if (root.popupOpen) root.close(); else root.open() }
    function preview(): void { root.runCli(["preview", "toggle"]) }
    function recenter(): void { root.runCli(["recenter"]) }
  }

  FileView {
    id: configView
    path: root.configPath
    watchChanges: true
    printErrors: false
    onFileChanged: reload()
    onLoaded: {
      try {
        var parsed = JSON.parse(text())
        root.layout = parsed
        if (parsed && parsed.monitors && parsed.monitors.length > 0 && root.selectedId === "") {
          root.selectedId = parsed.monitors[0].id
        }
      } catch (e) {
        console.log("omaglass: layout parse failed", e)
      }
    }
  }

  FileView {
    id: stateView
    path: root.statePath
    watchChanges: true
    printErrors: false
    onFileChanged: reload()
    onLoaded: {
      try {
        root.runtime = JSON.parse(text())
      } catch (e) {
        console.log("omaglass: state parse failed", e)
      }
    }
  }

  WidgetButton {
    id: button
    anchors.fill: parent
    bar: root.bar
    text: root.hasOutputs ? "\u{F02AA} " + Commons.I18n.formatNumber(root.activeCount) : "\u{F02AA}"
    active: root.isRunning
    tooltipText: root.popupOpen ? "" : (root.isRunning || root.hasOutputs
      ? strings.t("tooltip.active").arg(root.statusLine())
      : strings.t("tooltip.idle"))
    onPressed: function(mouseButton) {
      if (mouseButton === Qt.RightButton) {
        if (root.isRunning) root.runCli(["recenter"])
        else root.runCli(["preview", "start"])
      } else if (root.popupOpen) {
        root.close()
      } else {
        root.open()
      }
    }
  }

  component SmallLabel: Text {
    textFormat: Text.PlainText
    color: Commons.Util.alpha(Commons.Color.popups.text, 0.65)
    font.family: Style.font.family
    font.pixelSize: Style.font.caption
    font.bold: true
  }

  component PlainValue: Text {
    textFormat: Text.PlainText
    color: Commons.Color.popups.text
    font.family: Style.font.family
    font.pixelSize: Style.font.caption
  }

  PopupCard {
    id: popup
    anchorItem: root
    bar: root.bar
    owner: root
    open: root.popupOpen
    contentWidth: popup.fittedContentWidth(Style.space(480))
    contentHeight: popup.fittedContentHeight(mainCol.implicitHeight, Style.space(720))

    Flickable {
      id: scroller
      width: parent.width
      height: Math.min(mainCol.implicitHeight, Style.space(710))
      contentHeight: mainCol.implicitHeight
      clip: true
      boundsBehavior: Flickable.StopAtBounds
      flickableDirection: Flickable.VerticalFlick

      Column {
        id: mainCol
        width: scroller.width
        spacing: Style.space(10)

        // Header: title + live status + Preview/Recenter actions
        Item {
          width: parent.width
          implicitHeight: Math.max(titleCol.implicitHeight, headerBtns.implicitHeight)

          Column {
            id: titleCol
            anchors.left: parent.left
            anchors.verticalCenter: parent.verticalCenter
            spacing: Style.space(2)

            Text {
              textFormat: Text.PlainText
              text: strings.t("title")
              color: Commons.Color.popups.text
              font.family: Style.font.family
              font.pixelSize: Style.font.subtitle
              font.bold: true
            }
            Text {
              textFormat: Text.PlainText
              text: root.statusLine()
              color: root.isRunning ? Commons.Color.accent : Commons.Util.alpha(Commons.Color.popups.text, 0.65)
              font.family: Style.font.family
              font.pixelSize: Style.font.caption
            }
          }

          Row {
            id: headerBtns
            anchors.right: parent.right
            anchors.verticalCenter: parent.verticalCenter
            spacing: Style.space(6)

            Button {
              visible: root.isRunning
              text: strings.t("action.recenter")
              bordered: true
              fontSize: Style.font.caption
              horizontalPadding: Style.space(8)
              verticalPadding: Style.space(4)
              onClicked: root.runCli(["recenter"])
            }
            Button {
              text: root.isRunning ? strings.t("action.stop") : strings.t("action.preview")
              active: root.isRunning
              bordered: true
              fontSize: Style.font.caption
              horizontalPadding: Style.space(10)
              verticalPadding: Style.space(4)
              onClicked: root.runCli(["preview", root.isRunning ? "stop" : "start"])
            }
          }
        }

        // Presets row
        Column {
          width: parent.width
          spacing: Style.space(4)
          SmallLabel { text: strings.t("section.presets") }

          Row {
            width: parent.width
            spacing: Style.space(6)

            Repeater {
              model: [
                { key: "triple", labelKey: "preset.triple" },
                { key: "ultrawide", labelKey: "preset.ultrawide" },
                { key: "dual-main", labelKey: "preset.dualMain" },
                { key: "ring", labelKey: "preset.ring" }
              ]
              delegate: Button {
                required property var modelData
                width: (parent.width - Style.space(18)) / 4
                text: strings.t(modelData.labelKey)
                selected: root.activePreset === modelData.key
                bordered: true
                fontSize: Style.font.caption
                horizontalPadding: Style.space(6)
                verticalPadding: Style.space(5)
                onClicked: root.runCli(["preset", modelData.key])
              }
            }
          }
        }

        // Interactive 2D spatial layout canvas (supports both Auto-arc and free 2D drag)
        Column {
          width: parent.width
          spacing: Style.space(6)

          Item {
            width: parent.width
            implicitHeight: Math.max(canvasLbl.implicitHeight, canvasTools.implicitHeight)

            SmallLabel {
              id: canvasLbl
              anchors.left: parent.left
              anchors.verticalCenter: parent.verticalCenter
              text: strings.t("section.canvas")
            }

            Row {
              id: canvasTools
              anchors.right: parent.right
              anchors.verticalCenter: parent.verticalCenter
              spacing: Style.space(4)

              Button {
                text: strings.t("action.snapArc")
                selected: root.autoArrange
                bordered: true
                fontSize: Style.font.caption
                horizontalPadding: Style.space(7)
                verticalPadding: Style.space(3)
                onClicked: root.runCli(["setting", "auto-arrange", "true"])
              }
              Button {
                text: "◀"
                bordered: true
                enabled: root.selectedIndex > 0
                opacity: enabled ? 1 : 0.4
                fontSize: Style.font.caption
                horizontalPadding: Style.space(6)
                verticalPadding: Style.space(3)
                onClicked: if (root.selectedMonitor) root.runCli(["monitor", "move", root.selectedMonitor.id, "left"])
              }
              Button {
                text: "▶"
                bordered: true
                enabled: root.selectedIndex >= 0 && root.selectedIndex < root.monitors.length - 1
                opacity: enabled ? 1 : 0.4
                fontSize: Style.font.caption
                horizontalPadding: Style.space(6)
                verticalPadding: Style.space(3)
                onClicked: if (root.selectedMonitor) root.runCli(["monitor", "move", root.selectedMonitor.id, "right"])
              }
              Button {
                text: "+"
                bordered: true
                fontSize: Style.font.caption
                horizontalPadding: Style.space(7)
                verticalPadding: Style.space(3)
                onClicked: root.runCli(["monitor", "add"])
              }
              Button {
                text: "×"
                bordered: true
                enabled: root.monitors.length > 1 && root.selectedMonitor !== null
                opacity: enabled ? 1 : 0.4
                fontSize: Style.font.caption
                horizontalPadding: Style.space(7)
                verticalPadding: Style.space(3)
                onClicked: if (root.selectedMonitor) root.runCli(["monitor", "remove", root.selectedMonitor.id])
              }
            }
          }

          BorderSurface {
            id: stage
            width: parent.width
            height: Style.space(184)
            radius: Style.cornerRadius
            color: Commons.Util.alpha(Commons.Color.background, 0.55)
            borderSpec: Border.controlSpec("normal", Commons.Color.popups.text, Commons.Color.accent)
            clip: true

            // Angular coordinate system for 2D placement canvas:
            // yaw in [-105°, +105°] horizontally, pitch in [-28°, +36°] vertically
            readonly property real yawRange: 105.0
            readonly property real pitchMin: -28.0
            readonly property real pitchMax: 36.0
            readonly property real padX: Style.space(12)
            readonly property real padTop: Style.space(12)
            readonly property real padBottom: Style.space(30)
            readonly property real usableW: Math.max(1, width - padX * 2)
            readonly property real usableH: Math.max(1, height - padTop - padBottom)

            function yawToCenterX(yaw) {
              return padX + usableW * (0.5 + yaw / (yawRange * 2.0))
            }
            function centerXToYaw(cx) {
              var norm = (cx - padX) / usableW - 0.5
              return Math.max(-150, Math.min(150, norm * yawRange * 2.0))
            }
            function pitchToCenterY(pitch) {
              var frac = (pitchMax - pitch) / (pitchMax - pitchMin)
              return padTop + usableH * Math.max(0.05, Math.min(0.95, frac))
            }
            function centerYToPitch(cy) {
              var frac = (cy - padTop) / usableH
              var p = pitchMax - frac * (pitchMax - pitchMin)
              return Math.max(-35, Math.min(40, p))
            }

            // Subtle spatial reference crosshairs (0° yaw center & 0° horizon)
            Rectangle {
              x: stage.yawToCenterX(0)
              y: stage.padTop
              width: 1
              height: stage.usableH
              color: Commons.Util.alpha(Commons.Color.popups.text, 0.08)
            }
            Rectangle {
              x: stage.padX
              y: stage.pitchToCenterY(0)
              width: stage.usableW
              height: 1
              color: Commons.Util.alpha(Commons.Color.popups.text, 0.08)
            }

            // Mode badge (Arc vs Manual)
            Text {
              anchors.top: parent.top
              anchors.right: parent.right
              anchors.margins: Style.space(6)
              textFormat: Text.PlainText
              text: root.autoArrange ? strings.t("canvas.modeArc") : strings.t("canvas.modeManual")
              color: Commons.Util.alpha(Commons.Color.popups.text, 0.45)
              font.family: Style.font.family
              font.pixelSize: Math.max(8, Style.font.caption - 3)
            }

            Text {
              visible: root.monitors.length === 0
              anchors.centerIn: parent
              textFormat: Text.PlainText
              text: strings.t("canvas.empty")
              color: Commons.Util.alpha(Commons.Color.popups.text, 0.55)
              font.family: Style.font.family
              font.pixelSize: Style.font.caption
            }

            // Draggable virtual monitor cards positioned by real (yaw_deg, pitch_deg)
            Repeater {
              model: root.monitors
              delegate: BorderSurface {
                id: card
                required property var modelData
                required property int index

                readonly property bool isSel: root.selectedMonitor && root.selectedMonitor.id === modelData.id
                readonly property real dist: Math.max(0.5, Number(modelData.distance_m || 2.2))
                readonly property real physW: Math.max(0.4, Number(modelData.physical_width_m || 1.6))
                readonly property real aspect: Number(modelData.width || 1920) / Math.max(1, Number(modelData.height || 1080))
                readonly property real angW: 2.0 * Math.atan((physW * 0.5) / dist) * (180.0 / Math.PI)
                readonly property real cardW: Math.max(Style.space(58), Math.min(stage.usableW * 0.72, stage.usableW * (angW / (stage.yawRange * 2.0))))
                readonly property real cardH: Math.max(Style.space(38), Math.min(Style.space(72), cardW / Math.max(1.25, aspect * 0.85)))

                property bool draggingCard: false
                property real dragX: 0
                property real dragY: 0

                readonly property real modelX: Math.max(4, Math.min(stage.width - cardW - 4, stage.yawToCenterX(Number(modelData.yaw_deg || 0)) - cardW * 0.5))
                readonly property real modelY: Math.max(4, Math.min(stage.height - stage.padBottom - cardH, stage.pitchToCenterY(Number(modelData.pitch_deg || 0) + root.globalElevation * 0.5) - cardH * 0.5))

                x: draggingCard ? dragX : modelX
                y: draggingCard ? dragY : modelY
                z: draggingCard ? 10 : (isSel ? 5 : 1)
                width: cardW
                height: cardH
                radius: Math.max(4, Style.cornerRadius)
                color: isSel
                  ? Commons.Util.alpha(Commons.Color.accent, draggingCard ? 0.42 : 0.28)
                  : Commons.Util.alpha(Commons.Color.popups.text, 0.12)
                borderSpec: isSel
                  ? Border.flat(Commons.Color.accent, 2)
                  : Border.controlSpec("normal", Commons.Color.popups.text, Commons.Color.accent)

                Behavior on x { enabled: !card.draggingCard; NumberAnimation { duration: Style.duration(140); easing.type: Easing.OutCubic } }
                Behavior on y { enabled: !card.draggingCard; NumberAnimation { duration: Style.duration(140); easing.type: Easing.OutCubic } }
                Behavior on width { NumberAnimation { duration: Style.duration(140); easing.type: Easing.OutCubic } }
                Behavior on height { NumberAnimation { duration: Style.duration(140); easing.type: Easing.OutCubic } }

                Column {
                  anchors.centerIn: parent
                  width: parent.width - Style.space(6)
                  spacing: Style.space(1)

                  Text {
                    width: parent.width
                    horizontalAlignment: Text.AlignHCenter
                    elide: Text.ElideRight
                    textFormat: Text.PlainText
                    text: String(modelData.name || modelData.id)
                    color: Commons.Color.popups.text
                    font.family: Style.font.family
                    font.pixelSize: Math.max(10, Style.font.caption - 1)
                    font.bold: true
                  }
                  Text {
                    width: parent.width
                    horizontalAlignment: Text.AlignHCenter
                    elide: Text.ElideRight
                    textFormat: Text.PlainText
                    text: String(modelData.width) + "×" + String(modelData.height)
                    color: Commons.Util.alpha(Commons.Color.popups.text, 0.72)
                    font.family: Style.font.family
                    font.pixelSize: Math.max(8, Style.font.caption - 3)
                  }
                  Text {
                    width: parent.width
                    horizontalAlignment: Text.AlignHCenter
                    textFormat: Text.PlainText
                    text: {
                      var yawVal = card.draggingCard ? stage.centerXToYaw(card.dragX + card.width * 0.5) : Number(modelData.yaw_deg || 0)
                      var pitchVal = card.draggingCard ? stage.centerYToPitch(card.dragY + card.height * 0.5) : Number(modelData.pitch_deg || 0)
                      return Commons.I18n.formatNumber(Math.round(yawVal)) + "° / " + Commons.I18n.formatNumber(Math.round(pitchVal)) + "°"
                    }
                    color: Commons.Util.alpha(Commons.Color.popups.text, 0.55)
                    font.family: Style.font.family
                    font.pixelSize: Math.max(8, Style.font.caption - 3)
                  }
                }

                MouseArea {
                  anchors.fill: parent
                  cursorShape: card.draggingCard ? Qt.ClosedHandCursor : Qt.OpenHandCursor
                  property real startMouseX: 0
                  property real startMouseY: 0
                  property real startCardX: 0
                  property real startCardY: 0
                  property bool movedEnough: false

                  onPressed: function(mouse) {
                    root.selectedId = modelData.id
                    var pt = mapToItem(stage, mouse.x, mouse.y)
                    startMouseX = pt.x
                    startMouseY = pt.y
                    startCardX = card.x
                    startCardY = card.y
                    card.dragX = card.x
                    card.dragY = card.y
                    movedEnough = false
                    card.draggingCard = true
                  }

                  onPositionChanged: function(mouse) {
                    if (!card.draggingCard) return
                    var pt = mapToItem(stage, mouse.x, mouse.y)
                    var dx = pt.x - startMouseX
                    var dy = pt.y - startMouseY
                    if (Math.abs(dx) > 4 || Math.abs(dy) > 4) movedEnough = true
                    card.dragX = Math.max(4, Math.min(stage.width - card.width - 4, startCardX + dx))
                    card.dragY = Math.max(4, Math.min(stage.height - stage.padBottom - card.height, startCardY + dy))
                  }

                  onReleased: {
                    if (!card.draggingCard) return
                    card.draggingCard = false
                    if (movedEnough) {
                      var newYaw = stage.centerXToYaw(card.dragX + card.width * 0.5)
                      var newPitch = stage.centerYToPitch(card.dragY + card.height * 0.5) - root.globalElevation * 0.5
                      root.runCli([
                        "monitor", "place", modelData.id,
                        newYaw.toFixed(1),
                        newPitch.toFixed(1)
                      ])
                    }
                  }
                }
              }
            }

            // Bottom indicator representing the physical primary display below the virtual screens
            Rectangle {
              anchors.bottom: parent.bottom
              anchors.bottomMargin: Style.space(6)
              anchors.horizontalCenter: parent.horizontalCenter
              width: Style.space(185)
              height: Style.space(18)
              radius: Style.space(4)
              color: Commons.Util.alpha(Commons.Color.popups.text, 0.08)

              Text {
                anchors.centerIn: parent
                textFormat: Text.PlainText
                text: strings.t("canvas.viewer")
                color: Commons.Util.alpha(Commons.Color.popups.text, 0.55)
                font.family: Style.font.family
                font.pixelSize: Math.max(9, Style.font.caption - 2)
              }
            }
          }
        }

        // Selected monitor actions & geometry editor
        Column {
          visible: root.selectedMonitor !== null
          width: parent.width
          spacing: Style.space(6)

          Item {
            width: parent.width
            implicitHeight: Math.max(selLbl.implicitHeight, winActions.implicitHeight)

            SmallLabel {
              id: selLbl
              anchors.left: parent.left
              anchors.verticalCenter: parent.verticalCenter
              text: root.selectedMonitor
                ? strings.t("section.selected").arg(String(root.selectedMonitor.name || root.selectedMonitor.id))
                : ""
            }

            Row {
              id: winActions
              anchors.right: parent.right
              anchors.verticalCenter: parent.verticalCenter
              spacing: Style.space(5)

              Button {
                text: strings.t("action.focus")
                bordered: true
                fontSize: Style.font.caption
                horizontalPadding: Style.space(7)
                verticalPadding: Style.space(3)
                onClicked: if (root.selectedMonitor) root.runCli(["monitor", "focus", root.selectedMonitor.id])
              }
              Button {
                text: strings.t("action.sendWindow")
                bordered: true
                fontSize: Style.font.caption
                horizontalPadding: Style.space(8)
                verticalPadding: Style.space(3)
                onClicked: if (root.selectedMonitor) root.runCli(["monitor", "send-active", root.selectedMonitor.id])
              }
            }
          }

          // Quick resolution chips
          Row {
            width: parent.width
            spacing: Style.space(5)

            Repeater {
              model: [
                { w: 1920, h: 1080, lbl: "1080p" },
                { w: 1920, h: 1200, lbl: "1200p" },
                { w: 2560, h: 1080, lbl: "21:9" },
                { w: 3840, h: 1080, lbl: "32:9" }
              ]
              delegate: Button {
                required property var modelData
                width: (parent.width - Style.space(15)) / 4
                text: modelData.lbl
                selected: root.selectedMonitor
                  && Number(root.selectedMonitor.width) === modelData.w
                  && Number(root.selectedMonitor.height) === modelData.h
                bordered: true
                fontSize: Style.font.caption
                horizontalPadding: Style.space(4)
                verticalPadding: Style.space(4)
                onClicked: if (root.selectedMonitor) {
                  root.runCli([
                    "monitor", "update", root.selectedMonitor.id,
                    "--width", String(modelData.w),
                    "--height", String(modelData.h)
                  ])
                }
              }
            }
          }

          // Virtual width slider
          Column {
            width: parent.width
            spacing: Style.space(2)
            Item {
              width: parent.width
              implicitHeight: wLbl.implicitHeight
              PlainValue { id: wLbl; anchors.left: parent.left; text: strings.t("field.width") }
              PlainValue {
                anchors.right: parent.right
                text: Commons.I18n.formatNumber(widthSlider.liveValue, 2) + " m"
              }
            }
            PanelSlider {
              id: widthSlider
              width: parent.width
              bar: root.bar
              minimum: 0.8
              maximum: 3.8
              step: 0.05
              value: root.selectedMonitor ? Number(root.selectedMonitor.physical_width_m || 1.65) : 1.65
              onReleased: function(v) {
                if (root.selectedMonitor) {
                  root.runCli(["monitor", "update", root.selectedMonitor.id, "--size", v.toFixed(2)])
                }
              }
            }
          }

          // Curvature slider
          Column {
            width: parent.width
            spacing: Style.space(2)
            Item {
              width: parent.width
              implicitHeight: cLbl.implicitHeight
              PlainValue { id: cLbl; anchors.left: parent.left; text: strings.t("field.curvature") }
              PlainValue {
                anchors.right: parent.right
                text: Commons.I18n.formatNumber(Math.round(curveSlider.liveValue * 100)) + "%"
              }
            }
            PanelSlider {
              id: curveSlider
              width: parent.width
              bar: root.bar
              minimum: 0.0
              maximum: 1.0
              step: 0.05
              value: root.selectedMonitor ? Number(root.selectedMonitor.curvature || 0.35) : 0.35
              onReleased: function(v) {
                if (root.selectedMonitor) {
                  root.runCli(["monitor", "update", root.selectedMonitor.id, "--curve", v.toFixed(2)])
                }
              }
            }
          }
        }

        // Global rig controls (Distance, Elevation, 3DoF toggle)
        Column {
          width: parent.width
          spacing: Style.space(6)

          SmallLabel { text: strings.t("section.global") }

          Column {
            width: parent.width
            spacing: Style.space(2)
            Item {
              width: parent.width
              implicitHeight: dLbl.implicitHeight
              PlainValue { id: dLbl; anchors.left: parent.left; text: strings.t("field.distance") }
              PlainValue {
                anchors.right: parent.right
                text: Commons.I18n.formatNumber(distSlider.liveValue, 1) + " m"
              }
            }
            PanelSlider {
              id: distSlider
              width: parent.width
              bar: root.bar
              minimum: 1.2
              maximum: 4.0
              step: 0.1
              value: root.globalDistance
              onReleased: function(v) { root.runCli(["setting", "distance", v.toFixed(1)]) }
            }
          }

          Column {
            width: parent.width
            spacing: Style.space(2)
            Item {
              width: parent.width
              implicitHeight: eLbl.implicitHeight
              PlainValue { id: eLbl; anchors.left: parent.left; text: strings.t("field.elevation") }
              PlainValue {
                anchors.right: parent.right
                text: (elevSlider.liveValue >= 0 ? "+" : "") + Commons.I18n.formatNumber(Math.round(elevSlider.liveValue)) + "°"
              }
            }
            PanelSlider {
              id: elevSlider
              width: parent.width
              bar: root.bar
              minimum: -15
              maximum: 25
              step: 1
              integer: true
              value: root.globalElevation
              onReleased: function(v) { root.runCli(["setting", "elevation", String(Math.round(v))]) }
            }
          }

          Toggle {
            width: parent.width
            label: strings.t("toggle.dof")
            description: strings.t("toggle.dofDesc")
            checked: root.dofEnabled
            onClicked: root.runCli(["setting", "dof", root.dofEnabled ? "false" : "true"])
          }

          Toggle {
            width: parent.width
            label: strings.t("toggle.autoStart")
            description: strings.t("toggle.autoStartDesc")
            checked: root.autoStart
            onClicked: root.runCli(["setting", "auto-start", root.autoStart ? "false" : "true"])
          }
        }

        // Bottom output actions
        Row {
          width: parent.width
          spacing: Style.space(8)

          Button {
            width: (parent.width - Style.space(8)) / 2
            text: strings.t("action.apply")
            bordered: true
            fontSize: Style.font.caption
            onClicked: root.runCli(["apply"])
          }
          Button {
            width: (parent.width - Style.space(8)) / 2
            text: strings.t("action.teardown")
            bordered: true
            enabled: root.hasOutputs || root.isRunning
            opacity: enabled ? 1 : 0.45
            fontSize: Style.font.caption
            onClicked: root.runCli(["teardown"])
          }
        }
      }
    }
  }
}
