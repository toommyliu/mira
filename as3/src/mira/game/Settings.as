package mira.game {
  import flash.display.MovieClip;
  import flash.display.Sprite;
  import flash.events.Event;
  import mira.Main;
  import mira.module.CustomName;
  import mira.module.AnimationLimiter;
  import mira.module.DisableCollisions;
  import mira.module.HideAds;
  import mira.module.HidePlayers;
  import mira.module.Redact;
  import mira.ui.BankSearch;

  [BridgeNamespace("settings")]
  public class Settings {
    private static const ads:HideAds = new HideAds();
    private static const collisions:DisableCollisions = new DisableCollisions();
    private static const animations:AnimationLimiter = new AnimationLimiter();
    private static const players:HidePlayers = HidePlayers.instance;
    private static const INFINITE_RANGE:int = 20000;
    private static const rangedActions:Vector.<Object> = new Vector.<Object>(6, true);
    private static var worldVisible:Boolean = true;

    private static function sanitizeText(value:String):String {
      return value ? value : "";
    }

    private static function applyWorldVisibility():void {
      Main.Game.world.visible = worldVisible;
    }

    [BridgeExport]
    public static function refresh(infiniteRange:Boolean, walkSpeed:int, provoke:Boolean, magnet:Boolean):void {
      if (!Auth.isLoggedIn() || !World.isLoaded()) {
        return;
      }
      // An unavailable action must not prevent the other settings from refreshing.
      var failure:Error;
      try {
        if (infiniteRange) {
          setInfiniteRange(true);
        }
      } catch (rangeError:Error) {
        failure = rangeError;
      }
      try {
        if (walkSpeed > 0) {
          setWalkSpeed(walkSpeed);
        }
      } catch (speedError:Error) {
        failure = speedError;
      }
      try {
        if (provoke) {
          provokeCell();
        }
      } catch (provokeError:Error) {
        failure = provokeError;
      }
      if (magnet) {
        enemyMagnet();
      }
      if (failure) {
        throw failure;
      }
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
    public static function setSkipCutscenes(enabled:Boolean):void {
      var game:Object = Main.Game;
      if (enabled) {
        game.ldrMC.addEventListener(Event.ADDED, onMovieLoad);
        if (game.mcExtSWF) {
          game.mcExtSWF.addEventListener(Event.ADDED, onMovieLoad);
        }
        onMovieLoad();
      } else {
        game.ldrMC.removeEventListener(Event.ADDED, onMovieLoad);
        if (game.mcExtSWF) {
          game.mcExtSWF.removeEventListener(Event.ADDED, onMovieLoad);
        }
        stopWatchingMovie(game);
      }
    }

    // AQW polls the overlay at priority zero. It must see a new child to enter the cutscene cell.
    private static function onMovieLoad(event:Event = null):void {
      var game:Object = Main.Game;
      game.addEventListener(Event.ENTER_FRAME, supplyMovie, false, 1);
      game.addEventListener(Event.ENTER_FRAME, dismissMovie, false, -1);
    }

    private static function stopWatchingMovie(game:Object):void {
      game.removeEventListener(Event.ENTER_FRAME, supplyMovie);
      game.removeEventListener(Event.ENTER_FRAME, dismissMovie);
    }

    private static function supplyMovie(event:Event):void {
      var game:Object = Main.Game;
      var world:Object = game.world;
      var overlay:MovieClip = game.mcExtSWF;
      if (!world || !overlay || overlay.numChildren || !game.ui || game.ui.visible || world.mapLoadInProgress) {
        return;
      }
      if (!world.cHandle || !world.cHandle.isPending()) {
        return;
      }

      // A slow or failed download must still let AQW run the cell's frame script.
      overlay.addChild(new Sprite());
      var loader:Object = game.ldrMC;
      loader.closeHistory(overlay);
      // The loading bar also serves foreground map assets.
      for (var file:String in loader.history) {
        return;
      }
      if (loader.parent) {
        loader.parent.removeChild(loader);
      }
    }

    private static function dismissMovie(event:Event):void {
      var game:Object = Main.Game;
      var world:Object = game.world;
      // Reusing a loading bar already on stage does not fire another ADDED.
      if (!world || !game.ldrMC.parent) {
        stopWatchingMovie(game);
      }
      if (!world || !game.mcExtSWF || (world.cHandle && world.cHandle.isPending())) {
        return;
      }
      // Failed external loads can hide both layers without attaching a child.
      if (game.mcExtSWF.numChildren || (worldVisible && world.visible === false &&
          game.ui && game.ui.visible === false && !world.mapLoadInProgress)) {
        game.clearExternamSWF();
        applyWorldVisibility();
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
    public static function setPresenting(visible:Boolean):void {
      ads.presenting = visible;
      players.presenting = visible;
      animations.presenting = visible;
      CustomName.instance.presenting = visible;
      Redact.instance.presenting = visible;
      BankSearch.setPresenting(visible);
    }

    [BridgeExport]
    public static function setRedacted(enabled:Boolean):void {
      Redact.instance.enabled = enabled;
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
    public static function setAuraHudsActive(active:Boolean):void {
      setAuraHudActive("pAurasUI", active);
      setAuraHudActive("tAurasUI", active);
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
