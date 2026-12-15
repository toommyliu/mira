package mira.game {
  import flash.events.Event;
  import mira.Main;
  import mira.module.CustomName;
  import mira.module.AnimationLimiter;
  import mira.module.DisableCollisions;
  import mira.module.HideAds;
  import mira.module.HidePlayers;

  [BridgeNamespace("settings")]
  public class Settings {
    private static const ads:HideAds = new HideAds();
    private static const collisions:DisableCollisions = new DisableCollisions();
    private static const animations:AnimationLimiter = new AnimationLimiter();
    private static const players:HidePlayers = new HidePlayers();
    private static const INFINITE_RANGE:int = 20000;
    private static const rangedActions:Vector.<Object> = new Vector.<Object>(6, true);
    private static var worldVisible:Boolean = true;
    // The game waits up to 450 frames for the map, 3 s, then 450 frames for the movie. This is that long at its 24 fps.
    private static const CUTSCENE_SECONDS:Number = 40.5;
    private static var cutsceneWaits:int = 0;
    private static var cutsceneTimed:Object;

    private static function sanitizeText(value:String):String {
      return value ? value : "";
    }

    private static function applyWorldVisibility():void {
      Main.Game.world.visible = worldVisible;
    }

    [BridgeExport]
    public static function setInfiniteRange(enabled:Boolean):void {
      var world:* = Main.Game.world;
      var active:* = world && world.actions ? world.actions.active : null;
      var i:int;
      // Release displaced actions before applying the new bar, even when two slots swap.
      for (i = 0; i < rangedActions.length; i++) {
        var current:Object = active ? active[i] : null;
        if (rangedActions[i] !== current) {
          restoreRange(rangedActions[i]);
          rangedActions[i] = current;
        }
      }
      for (i = 0; i < rangedActions.length; i++) {
        var action:Object = rangedActions[i];
        if (!enabled) {
          restoreRange(action);
          rangedActions[i] = null;
        }
        else if (action && action.range !== INFINITE_RANGE && action.hasOwnProperty("range")) {
          // The game deep-copies the potion action on class changes, including its range.
          action.__miraOriginalRange = action.range;
          action.range = INFINITE_RANGE;
        }
      }
    }

    private static function restoreRange(action:Object):void {
      if (action && action.hasOwnProperty("__miraOriginalRange")) {
        if (action.range === INFINITE_RANGE) {
          action.range = action.__miraOriginalRange;
        }
        delete action.__miraOriginalRange;
      }
    }

    [BridgeExport]
    public static function provokeCell():void {
      Main.Game.world.aggroAllMon();
    }

    [BridgeExport]
    public static function enemyMagnet():void {
      var world:Object = Main.Game.world;
      if (world.myAvatar && world.myAvatar.target != null && world.myAvatar.target.npcType == "monster") {
        world.myAvatar.target.pMC.x = world.myAvatar.pMC.x;
        world.myAvatar.target.pMC.y = world.myAvatar.pMC.y;
      }
    }

    [BridgeExport]
    public static function skipCutscenes():void {
      var game:Object = Main.Game;
      var world:Object = game.world;
      if (!game.mcExtSWF || !world) {
        return;
      }
      // Mira calls this twice a second.
      var expired:Boolean = expireCutscene(world, CUTSCENE_SECONDS * 2);
      var pending:Boolean = cutscenePending(world);
      // Failed external loads can hide both layers without attaching a child.
      if (expired || (game.mcExtSWF.numChildren ? !pending : (worldVisible && world.visible === false &&
          game.ui && game.ui.visible === false && !world.mapLoadInProgress))) {
        game.clearExternamSWF();
        applyWorldVisibility();
      }
    }

    // The game enters a cutscene's cell on the first frame that finds the movie attached, so a pending one keeps its movie.
    private static function cutscenePending(world:Object):Boolean {
      return world && world.cHandle && world.cHandle.isPending();
    }

    private static function expireCutscene(world:Object, patience:Number):Boolean {
      var pending:Boolean = cutscenePending(world);
      if (!pending || world.cHandle !== cutsceneTimed) {
        cutsceneWaits = 0;
        cutsceneTimed = pending ? world.cHandle : null;
      }
      if (!pending || ++cutsceneWaits < patience) {
        return false;
      }
      cutsceneWaits = 0;
      world.cHandle.cancel();
      var leaf:Object = world.map && world.mapEntered && !world.mapLoadInProgress ? world.myLeaf() : null;
      // While a cutscene is pending, moveToCell tears the cell down and tells the server but leaves the map on its frame.
      if (leaf && leaf.strFrame) {
        world.moveToCell(leaf.strFrame, leaf.strPad, true);
      }
      return true;
    }

    private static function awaitCutsceneEnd(event:Event = null):void {
      Main.Game.addEventListener(Event.ENTER_FRAME, endUndrawnCutscene);
    }

    private static function endUndrawnCutscene(event:Event):void {
      var game:Object = Main.Game;
      var world:Object = game.world;
      var expired:Boolean = expireCutscene(world, CUTSCENE_SECONDS * game.stage.frameRate);
      if (cutscenePending(world)) {
        return;
      }
      game.removeEventListener(Event.ENTER_FRAME, endUndrawnCutscene);
      if (expired || (game.mcExtSWF && game.mcExtSWF.numChildren)) {
        game.clearExternamSWF();
        if (world) {
          applyWorldVisibility();
        }
      }
    }

    [BridgeExport]
    public static function setCustomName(name:String):void {
      CustomName.instance.setName(sanitizeText(name));
    }

    [BridgeExport]
    public static function setCustomGuild(name:String):void {
      CustomName.instance.setGuild(sanitizeText(name));
    }

    [BridgeExport]
    public static function resetCustomName():void {
      CustomName.instance.resetName();
    }

    [BridgeExport]
    public static function resetCustomGuild():void {
      CustomName.instance.resetGuild();
    }

    [BridgeExport]
    public static function setWalkSpeed(speed:int):void {
      Main.Game.world.WALKSPEED = speed;
    }

    [BridgeExport]
    public static function setFrameRate(fps:int):void {
      var game:* = Main.Game;
      var preference:* = game && game.litePreference ? game.litePreference.data : null;
      if (preference) {
        // The client's Max FPS option saves only 30, 48, 60, or 0 for the rate the stage had
        // when the client loaded, which is the loader's own frame rate. Game.defaultFPS is private.
        var own:int = Main.getInstance().loaderInfo.frameRate;
        var option:int = fps == 30 || fps == 48 || fps == 60 ? fps : (fps == own ? 0 : -1);
        if (option >= 0 && preference.nMaxFPS != option) {
          preference.nMaxFPS = option;
          game.litePreference.flush();
        }
      }
      setStageFrameRate(fps);
    }

    [BridgeExport]
    public static function setStageFrameRate(fps:int):void {
      Main.getInstance().getStage().frameRate = fps;
    }

    [BridgeExport]
    public static function setAdsVisible(visible:Boolean):void {
      ads.enabled = !visible;
    }

    [BridgeExport]
    public static function setCollisionsEnabled(enabled:Boolean):void {
      collisions.enabled = !enabled;
    }

    [BridgeExport]
    public static function setAnimationsEnabled(enabled:Boolean):void {
      animations.enabled = !enabled;
    }

    [BridgeExport]
    public static function setOtherPlayersVisible(visible:Boolean):void {
      players.enabled = !visible;
    }

    [BridgeExport]
    public static function setDrawn(drawn:Boolean):void {
      var game:Object = Main.Game;
      setAuraHudActive("pAurasUI", drawn);
      setAuraHudActive("tAurasUI", drawn);
      if (!game.mcExtSWF) {
        return;
      }
      // The game adds ldrMC to the stage when it starts loading a movie, and nothing else marks a cutscene whose movie never arrives.
      if (drawn) {
        game.mcExtSWF.removeEventListener(Event.ADDED, awaitCutsceneEnd);
        game.ldrMC.removeEventListener(Event.ADDED, awaitCutsceneEnd);
        game.removeEventListener(Event.ENTER_FRAME, endUndrawnCutscene);
      }
      else {
        game.mcExtSWF.addEventListener(Event.ADDED, awaitCutsceneEnd);
        game.ldrMC.addEventListener(Event.ADDED, awaitCutsceneEnd);
        awaitCutsceneEnd();
      }
    }

    private static function setAuraHudActive(field:String, active:Boolean):void {
      var game:* = Main.Game;
      var hud:* = game[field];
      if (hud == null || (hud.parent != null) == active) {
        return;
      }
      if (active) {
        game[field] = new (Object(hud).constructor)(game);
      }
      else {
        hud.cleanup();
      }
    }

    [BridgeExport]
    public static function setWorldVisible(visible:Boolean):void {
      worldVisible = visible;
      applyWorldVisibility();
    }
  }
}
