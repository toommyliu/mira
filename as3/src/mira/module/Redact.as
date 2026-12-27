package mira.module {
  import flash.display.Bitmap;
  import flash.display.DisplayObject;
  import flash.display.DisplayObjectContainer;
  import flash.display.Loader;
  import flash.display.Sprite;
  import flash.events.Event;
  import flash.events.IOErrorEvent;
  import flash.events.SecurityErrorEvent;
  import flash.net.URLRequest;
  import flash.system.ApplicationDomain;
  import flash.system.LoaderContext;
  import flash.text.TextField;
  import flash.text.TextFieldType;
  import flash.utils.Dictionary;
  import flash.utils.getQualifiedClassName;
  import flash.utils.getTimer;
  import mira.Main;
  import mira.generated.EquipmentSlot;

  public class Redact extends FrameEffect {
    public static const instance:Redact = new Redact();

    private static const NAME:String = "Player";
    private static const PORTRAIT:String = "PLAYER";
    private static const HOUSE:String = "Player's House";
    private static const ARMOR_LINK:String = "Peasant";
    private static const SWORD_FILE:String = "items/swords/sword01.swf";
    private static const SWORD_CLASS:String = "sword01";
    private static const COVER_NAME:String = "__miraRedactCover";
    private static const LOGIN_DEPTH:int = 8;
    private static const POPUP_DEPTH:int = 4;
    private static const RETRY_MS:int = 5000;
    private static const CURRENCY_TEXT:RegExp = /^\d[\d,]*g?$/;
    private static const ARMOR_SLOTS:Array = [
      "chest", "hip", "idlefoot", "frontfoot", "backfoot",
      "frontshoulder", "backshoulder", "frontthigh", "backthigh",
      "frontshin", "backshin", "robe", "backrobe"
    ];

    private var renderPending:Boolean;
    private var shown:Dictionary = new Dictionary(true);
    private var texts:Dictionary = new Dictionary(true);
    private var covers:Dictionary = new Dictionary(true);
    private var masked:Dictionary = new Dictionary(true);
    private var dressed:Dictionary = new Dictionary(true);
    private var verified:Dictionary = new Dictionary(true);
    private var dressedClones:Dictionary = new Dictionary(true);
    private var concealedChars:Dictionary = new Dictionary(true);
    private var areaOverridden:Boolean;
    private var gear:Object;
    private var loading:Object;
    private var retryAfter:int;

    override protected function onToggle(game:*):void {
      if (running) {
        game.stage.addEventListener(Event.RENDER, onRender);
        if (game.sfc) {
          game.sfc.addEventListener("onExtensionResponse", requestRender);
        }
        retryAfter = 0;
        loadGear(game);
        apply(game);
        requestRender();
        return;
      }
      game.stage.removeEventListener(Event.RENDER, onRender);
      if (game.sfc) {
        game.sfc.removeEventListener("onExtensionResponse", requestRender);
      }
      renderPending = false;
      if (!enabled) {
        restore(game);
      } else {
        verified = new Dictionary(true);
      }
    }

    override protected function onFrame(game:*):void {
      requestRender();
    }

    // Ruffle broadcasts RENDER right before drawing, and only on an invalidated stage.
    private function requestRender(event:Event = null):void {
      if (!renderPending) {
        renderPending = true;
        Main.Game.stage.invalidate();
      }
    }

    private function onRender(event:Event):void {
      renderPending = false;
      apply(Main.Game);
    }

    private function apply(game:*):void {
      var world:* = game.world;
      if (world == null || world.myAvatar == null) {
        maskLogin(game);
        return;
      }
      if (gear == null && loading == null && getTimer() >= retryAfter) {
        loadGear(game);
      }
      for each (var avatar:* in world.avatars) {
        if (avatar && avatar.pMC) {
          redactAvatar(avatar);
        }
      }
      var cloneMap:Boolean = isCloneMap(world);
      if (cloneMap) {
        redactCloneMonsters(world);
      }
      redactPortraits(game.ui, world, cloneMap);
      redactInterface(game.ui, world);
      if (world.map) {
        rewrite(world.map.txtHouse, HOUSE);
      }
    }

    private static function isCloneMap(world:*):Boolean {
      return Boolean(world && world.objExtra && Number(world.objExtra["bChar"]) == 1);
    }

    private function redactCloneMonsters(world:*):void {
      if (!world.monsters) {
        return;
      }
      var gender:String = world.myAvatar && world.myAvatar.objData && world.myAvatar.objData.strGender
        ? String(world.myAvatar.objData.strGender)
        : "M";
      for each (var mon:* in world.monsters) {
        var pMC:* = mon ? mon.pMC : null;
        if (!pMC) {
          continue;
        }
        if (pMC.pname) {
          rewrite(pMC.pname.ti, NAME);
        }
        var mc:* = cloneChar(pMC);
        if (!mc) {
          continue;
        }
        if (gear == null) {
          if (mc.visible) {
            mc.visible = false;
            concealedChars[pMC] = true;
          }
          continue;
        }
        if (pMC in concealedChars) {
          delete concealedChars[pMC];
          if (!liteHidesMonsters(Main.Game)) {
            mc.visible = true;
          }
        }
        hideGearSlots(mc, false);
        var armor:Object = gear[gender];
        if (armor && !wears(mc.chest, armor.chest)) {
          dressDummy(mc, gender, armor.domain, world);
        }
        if (!wears(mc.weapon, gear.sword)) {
          arm(mc.weapon, gear.sword);
        }
        dressedClones[pMC] = true;
      }
    }

    private static function cloneChar(pMC:*):* {
      if ("mcChar" in pMC && pMC.mcChar) {
        return pMC.mcChar;
      }
      if (pMC is DisplayObjectContainer && DisplayObjectContainer(pMC).numChildren > 1) {
        return DisplayObjectContainer(pMC).getChildAt(1);
      }
      return null;
    }

    private static function dressDummy(
      mc:*,
      gender:String,
      domain:ApplicationDomain,
      world:*
    ):void {
      var prefix:String = ARMOR_LINK + gender;
      if (mc.head is DisplayObjectContainer) {
        var headClass:Class = definition(domain, prefix + "Head");
        if (headClass == null && world && world.getClass is Function) {
          headClass = world.getClass("mcHead" + gender) as Class;
        }
        if (headClass != null) {
          swapCloneFace(DisplayObjectContainer(mc.head), headClass);
        }
      }
      replaceSlot(mc.chest, definition(domain, prefix + "Chest"));
      replaceSlot(mc.hip, definition(domain, prefix + "Hip"));
      replaceSlot(mc.idlefoot, definition(domain, prefix + "FootIdle"));
      var foot:Class = definition(domain, prefix + "Foot");
      replaceSlot(mc.frontfoot, foot);
      if (mc.frontfoot) {
        mc.frontfoot.visible = false;
      }
      replaceSlot(mc.backfoot, foot);
      var shoulder:Class = definition(domain, prefix + "Shoulder");
      replaceSlot(mc.frontshoulder, shoulder);
      replaceSlot(mc.backshoulder, shoulder);
      var hand:Class = definition(domain, prefix + "Hand");
      replaceSlotAt0(mc.fronthand, hand);
      replaceSlotAt0(mc.backhand, hand);
      var thigh:Class = definition(domain, prefix + "Thigh");
      replaceSlot(mc.frontthigh, thigh);
      replaceSlot(mc.backthigh, thigh);
      var shin:Class = definition(domain, prefix + "Shin");
      replaceSlot(mc.frontshin, shin);
      replaceSlot(mc.backshin, shin);
      replaceOptionalSlot(mc.robe, definition(domain, prefix + "Robe"));
      replaceOptionalSlot(mc.backrobe, definition(domain, prefix + "RobeBack"));
    }

    private static function replaceSlot(slot:*, piece:Class):void {
      if (!slot || !piece || !(slot is DisplayObjectContainer)) {
        return;
      }
      var container:DisplayObjectContainer = DisplayObjectContainer(slot);
      while (container.numChildren > 0) {
        container.removeChildAt(0);
      }
      container.addChild(new piece());
    }

    private static function replaceSlotAt0(slot:*, piece:Class):void {
      if (!slot || !piece || !(slot is DisplayObjectContainer)) {
        return;
      }
      var container:DisplayObjectContainer = DisplayObjectContainer(slot);
      if (container.numChildren > 0) {
        container.removeChildAt(0);
      }
      container.addChildAt(new piece(), 0);
    }

    private static function replaceOptionalSlot(slot:*, piece:Class):void {
      if (!slot) {
        return;
      }
      if (piece) {
        replaceSlot(slot, piece);
        slot.visible = true;
      } else {
        slot.visible = false;
      }
    }

    private static function swapFace(head:DisplayObjectContainer, faceClass:Class):void {
      var existing:DisplayObject = head.getChildByName("face");
      if (existing is faceClass) {
        return;
      }
      if (existing) {
        head.removeChild(existing);
      }
      var face:DisplayObject = head.addChildAt(new faceClass(), 0);
      face.name = "face";
    }

    // AvatarMCCopier adds the clone face unnamed at index 0 rather than naming it "face".
    private static function swapCloneFace(head:DisplayObjectContainer, faceClass:Class):void {
      var existing:DisplayObject = head.getChildByName("face");
      if (!existing && head.numChildren > 0) {
        var first:DisplayObject = head.getChildAt(0);
        var hair:* = "hair" in head ? head["hair"] : null;
        var helm:* = "helm" in head ? head["helm"] : null;
        if (first != hair && first != helm) {
          existing = first;
        }
      }
      if (existing is faceClass) {
        return;
      }
      if (existing) {
        head.removeChild(existing);
      }
      head.addChildAt(new faceClass(), 0);
    }

    private function redactAvatar(avatar:*):void {
      var pMC:* = avatar.pMC;
      if (pMC.pname) {
        setText(pMC.pname.ti, NAME);
        setText(pMC.pname.tg, "");
      }
      if (pMC.bubble && pMC.bubble.visible) {
        pMC.bubble.visible = false;
      }
      if (avatar.petMC && avatar.petMC.visible) {
        avatar.petMC.visible = false;
      }
      var rune:* = pMC.cShadow;
      if (rune && rune.visible) {
        rune.visible = false;
        if (pMC.shadow && (avatar.isMyAvatar || !HidePlayers.instance.enabled)) {
          pMC.shadow.alpha = 1;
        }
      }
      var mc:* = pMC.mcChar;
      if (!mc) {
        return;
      }
      // Once already redressed, let AQW's crowd rasterization stay cached unless a late load altered it.
      if (isVerifiedRaster(mc, pMC)) {
        return;
      }
      if (pMC.isRasterized) {
        thaw(avatar);
      }
      var showBackHair:Boolean = "bBackHair" in pMC
        && Boolean(pMC.bBackHair)
        && !("helmBackHair" in pMC && pMC.helmBackHair);
      hideGearSlots(mc, showBackHair);
      if (gear == null || !avatarReady(avatar, pMC)) {
        if (mc.visible) {
          mc.visible = false;
          concealedChars[pMC] = true;
        }
        return;
      }
      if (pMC in concealedChars) {
        delete concealedChars[pMC];
        if (avatar.isMyAvatar || (!HidePlayers.instance.enabled && !liteHidesPlayers(Main.Game))) {
          mc.visible = true;
        }
      }
      var armor:Object = gear[pMC.strGender];
      if (armor && !wears(mc.chest, armor.chest) && pMC.loadArmorPiecesFromDomain is Function) {
        normalizeArmorSlots(mc, pMC.strGender, armor.domain);
        pMC.loadArmorPiecesFromDomain(ARMOR_LINK, armor.domain);
      }
      if (!wears(mc.weapon, gear.sword)) {
        arm(mc.weapon, gear.sword);
      }
      dressed[pMC] = true;
      verified[pMC] = true;
    }

    private static function normalizeArmorSlots(
      mc:*,
      gender:String,
      domain:ApplicationDomain
    ):void {
      for each (var slotName:String in ARMOR_SLOTS) {
        var slot:DisplayObjectContainer = mc[slotName] as DisplayObjectContainer;
        if (slot) {
          while (slot.numChildren > 1) {
            slot.removeChildAt(1);
          }
        }
      }
      if (mc.head is DisplayObjectContainer) {
        stripRasterWraps(DisplayObjectContainer(mc.head), 0);
      }
      var starterHand:Class = definition(domain, ARMOR_LINK + gender + "Hand");
      for each (var handName:String in ["fronthand", "backhand"]) {
        var hand:DisplayObjectContainer = mc[handName] as DisplayObjectContainer;
        if (!hand) {
          continue;
        }
        stripRasterWraps(hand, 0);
        if (starterHand) {
          for (var i:int = hand.numChildren - 1; i >= 1; i--) {
            if (hand.getChildAt(i) is starterHand) {
              hand.removeChildAt(i);
            }
          }
        }
      }
    }

    private static function stripRasterWraps(container:DisplayObjectContainer, fromIndex:int):void {
      for (var i:int = container.numChildren - 1; i >= fromIndex; i--) {
        var child:DisplayObject = container.getChildAt(i);
        if (!child || child.name != "rasterWrap") {
          continue;
        }
        if (child is DisplayObjectContainer) {
          var wrap:DisplayObjectContainer = DisplayObjectContainer(child);
          for (var j:int = 0; j < wrap.numChildren; j++) {
            var bmp:Bitmap = wrap.getChildAt(j) as Bitmap;
            if (bmp && bmp.bitmapData) {
              bmp.bitmapData.dispose();
            }
          }
        }
        container.removeChildAt(i);
      }
    }

    private function isVerifiedRaster(mc:*, pMC:*):Boolean {
      if (!pMC.isRasterized || !(pMC in verified) || gear == null) {
        return false;
      }
      var armor:Object = gear[pMC.strGender];
      if (!armor) {
        return false;
      }
      if (!wearsOrRasterized(mc.chest, armor.chest) || !wearsOrRasterized(mc.weapon, gear.sword)) {
        return false;
      }
      if (mc.cape && mc.cape.visible) {
        return false;
      }
      if (mc.weaponOff && mc.weaponOff.visible) {
        return false;
      }
      if (mc.head && mc.head.helm && mc.head.helm.visible) {
        return false;
      }
      return true;
    }

    private static function wearsOrRasterized(slot:*, piece:Class):Boolean {
      if (!slot || slot.numChildren == 0) {
        return true;
      }
      var first:DisplayObject = slot.getChildAt(0);
      if (slot.numChildren == 1) {
        return first is piece && first.visible;
      }
      return slot.numChildren == 2
        && first
        && first.name == "rasterWrap"
        && slot.getChildAt(1) is piece;
    }

    private static function avatarReady(avatar:*, pMC:*):Boolean {
      if ("isLoaded" in pMC && pMC.isLoaded === false) {
        return false;
      }
      if (avatar.isMyAvatar && "FirstLoad" in avatar && avatar.FirstLoad === true) {
        return false;
      }
      return true;
    }

    private static function hideGearSlots(mc:*, showBackHair:Boolean):void {
      if (mc.weaponOff && mc.weaponOff.visible) {
        mc.weaponOff.visible = false;
      }
      if (mc.weaponFist && mc.weaponFist.visible) {
        mc.weaponFist.visible = false;
      }
      if (mc.weaponFistOff && mc.weaponFistOff.visible) {
        mc.weaponFistOff.visible = false;
      }
      hideGauntlet(mc.fronthand);
      hideGauntlet(mc.backhand);
      if (mc.cape && mc.cape.visible) {
        mc.cape.visible = false;
      }
      if (mc.head) {
        if (mc.head.helm && mc.head.helm.visible) {
          mc.head.helm.visible = false;
        }
        if (mc.head.hair && !mc.head.hair.visible) {
          mc.head.hair.visible = true;
        }
      }
      if (mc.backhair) {
        if (mc.backhair.visible != showBackHair) {
          mc.backhair.visible = showBackHair;
        }
      }
    }

    private static function hideGauntlet(hand:*):void {
      if (hand && hand.numChildren > 1) {
        var gauntlet:DisplayObject = hand.getChildAt(1);
        if (gauntlet && gauntlet.visible) {
          gauntlet.visible = false;
        }
      }
    }

    private function redactPortraits(ui:*, world:*, cloneMap:Boolean):void {
      if (!ui) {
        return;
      }
      redactPortrait(ui.mcPortrait, world);
      var target:* = world.myAvatar ? world.myAvatar.target : null;
      if (target && (target.npcType == "player" || cloneMap)) {
        redactPortrait(ui.mcPortraitTarget, world);
      }
    }

    private function redactPortrait(portrait:*, world:*):void {
      if (!portrait) {
        return;
      }
      setText(portrait.strName, PORTRAIT);
      var mcHead:* = portrait.mcHead;
      if (!mcHead) {
        return;
      }
      if (mcHead.head) {
        redactPortraitFace(mcHead.head, portrait, world);
        if (mcHead.head.helm && mcHead.head.helm.visible) {
          mcHead.head.helm.visible = false;
        }
        if (mcHead.head.hair && !mcHead.head.hair.visible) {
          mcHead.head.hair.visible = true;
        }
      }
      if (mcHead.backhair && mcHead.backhair.visible) {
        mcHead.backhair.visible = false;
      }
    }

    private function redactPortraitFace(head:*, portrait:*, world:*):void {
      if (!(head is DisplayObjectContainer)) {
        return;
      }
      var container:DisplayObjectContainer = DisplayObjectContainer(head);
      var gender:String = portraitGender(portrait, world);
      var faceClass:Class = gear && gear[gender] ? gear[gender].head as Class : null;
      if (faceClass == null && world && world.getClass is Function) {
        faceClass = world.getClass("mcHead" + gender) as Class;
      }
      if (faceClass != null) {
        swapFace(container, faceClass);
      } else {
        conceal(container.getChildByName("face"));
      }
    }

    private static function portraitGender(portrait:*, world:*):String {
      if (portrait.pAV && portrait.pAV.objData && portrait.pAV.objData.strGender) {
        return String(portrait.pAV.objData.strGender);
      }
      if (world && world.myAvatar && world.myAvatar.objData && world.myAvatar.objData.strGender) {
        return String(world.myAvatar.objData.strGender);
      }
      return "M";
    }

    private function redactInterface(ui:*, world:*):void {
      var hud:* = ui ? ui.mcInterface : null;
      if (hud) {
        conceal(hud.mcGold);
        conceal(hud.t1);
        maskWhisperPrefix(hud.tt, "To Player: ");
        maskWhisperPrefix(hud.ncPrefix, "To Player:");
        maskField(hud.te as TextField);
        maskField(hud.ncText as TextField);
        var area:* = hud.areaList;
        if (area) {
          conceal(area.cnt);
          var map:String = world.strMapName;
          if (area.title && map) {
            areaOverridden = true;
            rewrite(area.title.t1, map.charAt(0).toUpperCase() + map.substr(1));
          }
        }
      }
      if (ui) {
        conceal(ui.nc);
        var history:* = ui is DisplayObjectContainer
          ? DisplayObjectContainer(ui).getChildByName("mcHistory")
          : ("mcHistory" in ui ? ui.mcHistory : null);
        conceal(history);
        coverParty(ui.mcPartyFrame as DisplayObjectContainer);
        redactPopupCurrency(ui.mcPopup as DisplayObjectContainer);
      }
    }

    private function maskWhisperPrefix(field:*, replacement:String):void {
      if (!field || !field.text) {
        return;
      }
      var text:String = String(field.text);
      if (text.indexOf("To ") == 0 && text != replacement) {
        texts[field] = {original: text, shown: replacement};
        field.text = replacement;
      }
    }

    private function redactPopupCurrency(popup:DisplayObjectContainer):void {
      if (!popup || !popup.visible || popup.numChildren == 0) {
        return;
      }
      scanPopupCurrency(popup, 0);
    }

    private function scanPopupCurrency(node:DisplayObjectContainer, depth:int):void {
      if (depth > POPUP_DEPTH) {
        return;
      }
      var cls:String = getQualifiedClassName(node);
      if (cls.indexOf("LPFFrameCostDisplay") != -1 || cls.indexOf("LPFFrameEnhText") != -1) {
        return;
      }
      for each (var prop:String in ["mcGold", "mcCoins", "strGold", "strCoins"]) {
        if (prop in node) {
          conceal(node[prop]);
        }
      }
      var pillHost:Boolean = cls.indexOf("LPFListFooter") != -1
        || cls.indexOf("LPFFrameInvAQ") != -1
        || cls.indexOf("LPFFrameShopAQ") != -1
        || cls.indexOf("LPFFrameBankAQ") != -1;
      for (var i:int = 0; i < node.numChildren; i++) {
        var child:DisplayObject = node.getChildAt(i);
        var container:DisplayObjectContainer = child as DisplayObjectContainer;
        if (!container) {
          continue;
        }
        if (child is Sprite && isCurrencyPill(container, pillHost)) {
          conceal(container);
          continue;
        }
        scanPopupCurrency(container, depth + 1);
      }
    }

    private static function isCurrencyPill(
      pill:DisplayObjectContainer,
      pillHost:Boolean
    ):Boolean {
      if (pill.numChildren == 0 || pill.numChildren > 4) {
        return false;
      }
      var hasCurrencyText:Boolean = false;
      var hasCurrencyIcon:Boolean = false;
      for (var i:int = 0; i < pill.numChildren; i++) {
        var part:DisplayObject = pill.getChildAt(i);
        var tf:TextField = part as TextField;
        if (tf) {
          if (tf.type == TextFieldType.INPUT) {
            return false;
          }
          if (CURRENCY_TEXT.test(tf.text)) {
            hasCurrencyText = true;
          }
          continue;
        }
        var partClass:String = getQualifiedClassName(part);
        if (partClass.indexOf("LPFIconGold") != -1 || partClass.indexOf("LPFIconCoins") != -1) {
          hasCurrencyIcon = true;
        }
      }
      return hasCurrencyIcon || (pillHost && hasCurrencyText);
    }

    // AQW finds a party member by reading the panel's own name text back, so it stays as written.
    private function coverParty(frame:DisplayObjectContainer):void {
      if (!frame) {
        return;
      }
      for (var i:int = 0; i < frame.numChildren; i++) {
        var panel:DisplayObjectContainer = frame.getChildAt(i) as DisplayObjectContainer;
        var name:TextField = panel && "strName" in panel ? panel["strName"] as TextField : null;
        if (!name) {
          continue;
        }
        var cover:TextField = panel.getChildByName(COVER_NAME) as TextField;
        if (!cover) {
          cover = new TextField();
          cover.name = COVER_NAME;
          cover.defaultTextFormat = name.getTextFormat();
          cover.embedFonts = name.embedFonts;
          cover.filters = name.filters;
          cover.mouseEnabled = false;
          cover.selectable = false;
          cover.text = NAME;
          panel.addChildAt(cover, panel.getChildIndex(name) + 1);
          covers[panel] = true;
        }
        cover.x = name.x;
        cover.y = name.y;
        cover.width = name.width;
        cover.height = name.height;
        conceal(name);
      }
    }

    private function maskLogin(game:*):void {
      var login:DisplayObjectContainer = game.mcLogin as DisplayObjectContainer;
      if (!login || !login.stage) {
        return;
      }
      maskFields(login, 0);
      var servers:* = "sl" in login ? login["sl"] : null;
      if (servers && "txtServerSelect" in servers) {
        conceal(servers.txtServerSelect);
      }
    }

    private function maskFields(parent:DisplayObjectContainer, depth:int):void {
      if (depth > LOGIN_DEPTH) {
        return;
      }
      for (var i:int = 0; i < parent.numChildren; i++) {
        var child:DisplayObject = parent.getChildAt(i);
        var field:TextField = child as TextField;
        if (field) {
          if (field.type == TextFieldType.INPUT) {
            maskField(field);
          }
        } else if (child is DisplayObjectContainer) {
          maskFields(DisplayObjectContainer(child), depth + 1);
        }
      }
    }

    private function maskField(field:TextField):void {
      if (field && !field.displayAsPassword) {
        field.displayAsPassword = true;
        masked[field] = true;
      }
    }

    private function loadGear(game:*):void {
      if (gear != null || loading != null || !(game.getFilePath is Function)) {
        return;
      }
      var root:String = game.getFilePath();
      var parent:ApplicationDomain = Main.getInstance().getGameDomain();
      var batch:Object = {M: null, F: null, sword: null};
      loading = batch;
      for each (var gender:String in ["M", "F"]) {
        fetch(root + "classes/" + gender + "/peasant_skin.swf", parent, batch, gender);
      }
      fetch(root + SWORD_FILE, parent, batch, "sword");
    }

    // Each file gets its own domain: both armor files define the same internal symbol names.
    private function fetch(url:String, parent:ApplicationDomain, batch:Object, part:String):void {
      var loader:Loader = new Loader();
      loader.contentLoaderInfo.addEventListener(Event.COMPLETE, function(event:Event):void {
        var domain:ApplicationDomain = loader.contentLoaderInfo.applicationDomain;
        var piece:Class = definition(domain, part == "sword" ? SWORD_CLASS : ARMOR_LINK + part + "Chest");
        if (!piece) {
          abandon(batch);
          return;
        }
        batch[part] = part == "sword"
          ? piece
          : {domain: domain, chest: piece, head: definition(domain, ARMOR_LINK + part + "Head")};
        finishLoading(batch);
      });
      loader.contentLoaderInfo.addEventListener(IOErrorEvent.IO_ERROR, function(event:IOErrorEvent):void {
        abandon(batch);
      });
      loader.contentLoaderInfo.addEventListener(
        SecurityErrorEvent.SECURITY_ERROR,
        function(event:SecurityErrorEvent):void {
          abandon(batch);
        }
      );
      loader.load(new URLRequest(url), new LoaderContext(false, new ApplicationDomain(parent)));
    }

    private function abandon(batch:Object):void {
      if (loading == batch) {
        loading = null;
        retryAfter = getTimer() + RETRY_MS;
      }
    }

    private function finishLoading(batch:Object):void {
      if (loading != batch) {
        return;
      }
      for each (var part:* in batch) {
        if (part == null) {
          return;
        }
      }
      gear = batch;
      loading = null;
      if (running) {
        requestRender();
      }
    }

    private static function definition(domain:ApplicationDomain, name:String):Class {
      return domain.hasDefinition(name) ? domain.getDefinition(name) as Class : null;
    }

    private static function wears(slot:*, piece:Class):Boolean {
      return !slot || (slot.numChildren == 1 && slot.getChildAt(0) is piece && slot.getChildAt(0).visible);
    }

    // Not AvatarMC.loadWeapon: it builds the weapon from the avatar's equipped item.
    private static function arm(weapon:*, sword:Class):void {
      if (!weapon) {
        return;
      }
      while (weapon.numChildren > 0) {
        weapon.removeChildAt(0);
      }
      weapon.mcWeapon = weapon.addChild(new sword());
      weapon.visible = true;
    }

    private function conceal(target:*):void {
      if (!target || !target.visible) {
        return;
      }
      if (!(target in shown)) {
        shown[target] = true;
      }
      target.visible = false;
    }

    private function rewrite(field:*, text:String):void {
      if (!field || field.text == text) {
        return;
      }
      if (!(field in texts)) {
        texts[field] = {original: field.text, shown: text};
      } else {
        texts[field].shown = text;
      }
      field.text = text;
    }

    private function restore(game:*):void {
      var target:*;
      for (target in shown) {
        target.visible = shown[target];
      }
      shown = new Dictionary(true);
      for (target in texts) {
        if (target.text == texts[target].shown) {
          target.text = texts[target].original;
        }
      }
      texts = new Dictionary(true);
      for (target in covers) {
        var panel:DisplayObjectContainer = target as DisplayObjectContainer;
        var cover:DisplayObject = panel ? panel.getChildByName(COVER_NAME) : null;
        if (cover && cover.parent) {
          cover.parent.removeChild(cover);
        }
      }
      covers = new Dictionary(true);
      for (target in masked) {
        TextField(target).displayAsPassword = false;
      }
      masked = new Dictionary(true);
      restoreWorld(game);
      if (areaOverridden) {
        areaOverridden = false;
        if (game.updateAreaName is Function) {
          game.updateAreaName();
        }
      }
      CustomName.instance.reapply();
    }

    private function restoreWorld(game:*):void {
      var world:* = game.world;
      if (!world) {
        dressed = new Dictionary(true);
        verified = new Dictionary(true);
        dressedClones = new Dictionary(true);
        concealedChars = new Dictionary(true);
        return;
      }
      var hidePlayers:Boolean = HidePlayers.instance.enabled;
      var liteData:Object = game.litePreference ? game.litePreference.data : null;
      var liteHide:Boolean = Boolean(liteData && liteData.bHidePlayers);
      var disGround:Boolean = Boolean(liteData && liteData.bDisGround);
      var groundSelf:Boolean = Boolean(liteData && liteData.dOptions && liteData.dOptions["groundSelf"]);
      for each (var avatar:* in world.avatars) {
        if (!avatar || !avatar.pMC) {
          continue;
        }
        var pMC:* = avatar.pMC;
        var isMe:Boolean = Boolean(avatar.isMyAvatar);
        var charVisible:Boolean = isMe || (!hidePlayers && !liteHide);
        if (pMC.mcChar && pMC in concealedChars) {
          pMC.mcChar.visible = charVisible;
        }
        if (pMC in dressed) {
          redress(avatar);
        }
        restoreAvatarSlots(avatar, pMC, world, charVisible, hidePlayers, disGround, groundSelf);
        if (pMC.updateName is Function) {
          pMC.updateName();
        }
      }
      var hideMons:Boolean = liteHidesMonsters(game);
      if (world.monsters) {
        for each (var mon:* in world.monsters) {
          var monMC:* = mon ? mon.pMC : null;
          if (!monMC) {
            continue;
          }
          var monChar:* = cloneChar(monMC);
          if (monChar && monMC in concealedChars) {
            monChar.visible = !hideMons;
          }
          if (monMC in dressedClones && monChar && world.copyAvatarMC is Function) {
            // AvatarMCCopier overwrites parent.pAV with myAvatar; restore the monster reference.
            var savedAV:* = "pAV" in monMC ? monMC.pAV : null;
            try {
              world.copyAvatarMC(monChar);
            } finally {
              if ("pAV" in monMC) {
                monMC.pAV = savedAV;
              }
            }
          }
        }
      }
      dressed = new Dictionary(true);
      verified = new Dictionary(true);
      dressedClones = new Dictionary(true);
      concealedChars = new Dictionary(true);
      var me:* = world.myAvatar;
      if (!me) {
        return;
      }
      if (game.showPortrait is Function) {
        game.showPortrait(me);
      }
      if (me.target && game.showPortraitTarget is Function) {
        game.showPortraitTarget(me.target);
      }
    }

    private static function restoreAvatarSlots(
      avatar:*,
      pMC:*,
      world:*,
      charVisible:Boolean,
      hidePlayers:Boolean,
      disGround:Boolean,
      groundSelf:Boolean
    ):void {
      var eqp:* = avatar.objData ? avatar.objData.eqp : null;
      var leaf:* = avatar.dataLeaf;
      var mc:* = pMC.mcChar;
      if (mc) {
        if (mc.cape) {
          mc.cape.visible = Boolean(eqp && eqp.ba && (!leaf || leaf.showCloak !== false));
        }
        if (pMC.setHelmVisibility is Function && eqp && eqp.he && eqp.he.sLink) {
          pMC.setHelmVisibility(Boolean(!leaf || leaf.showHelm !== false));
        } else if (mc.head) {
          if (mc.head.helm) {
            mc.head.helm.visible = false;
          }
          if (mc.head.hair) {
            mc.head.hair.visible = true;
          }
          if (mc.backhair) {
            mc.backhair.visible = Boolean(pMC.bBackHair);
          }
        }
        if (mc.weaponOff) {
          mc.weaponOff.visible = Boolean(
            eqp && eqp.Weapon && (!("numChildren" in mc.weaponOff) || mc.weaponOff.numChildren > 0)
          );
        }
        showGauntlet(mc.fronthand);
        showGauntlet(mc.backhand);
      }
      if (avatar.petMC) {
        var petAllowed:Boolean = !(world.doLoadPet is Function) || Boolean(world.doLoadPet(avatar));
        avatar.petMC.visible = Boolean(
          (avatar.isMyAvatar || !hidePlayers) && pMC.visible && eqp && eqp.pe && petAllowed
        );
      }
      var hasRune:Boolean = Boolean(
        eqp && eqp.mi && pMC.cShadow && (!("numChildren" in pMC.cShadow) || pMC.cShadow.numChildren > 0)
      );
      var showRune:Boolean = hasRune && charVisible && (!disGround || (avatar.isMyAvatar && groundSelf));
      if (pMC.cShadow) {
        pMC.cShadow.visible = showRune;
      }
      if (pMC.shadow) {
        pMC.shadow.alpha = showRune || (hidePlayers && !avatar.isMyAvatar) ? 0 : 1;
      }
    }

    private static function showGauntlet(hand:*):void {
      if (hand && hand.numChildren > 1) {
        var gauntlet:DisplayObject = hand.getChildAt(1);
        if (gauntlet) {
          gauntlet.visible = true;
        }
      }
    }

    private static function liteHidesPlayers(game:*):Boolean {
      return Boolean(game && game.litePreference && game.litePreference.data && game.litePreference.data.bHidePlayers);
    }

    private static function liteHidesMonsters(game:*):Boolean {
      return Boolean(game && game.litePreference && game.litePreference.data && game.litePreference.data.bHideMons);
    }

    // The same steps AvatarMC.crowdSync takes when it stops caching a player.
    private static function thaw(avatar:*):void {
      var pMC:* = avatar.pMC;
      pMC.derasterizeChar();
      if (avatar.dataLeaf && avatar.dataLeaf.intState == 0) {
        pMC.mcChar.gotoAndStop("Dead");
      } else {
        pMC.mcChar.gotoAndPlay(pMC.mcChar.onMove ? "Walk" : "Idle");
      }
    }

    // Avatar.loadMovieAtES skips a rasterized avatar.
    private static function redress(avatar:*):void {
      var eqp:* = avatar.objData ? avatar.objData.eqp : null;
      if (!eqp || !avatar.pMC || !(avatar.loadMovieAtES is Function)) {
        return;
      }
      if (avatar.pMC.isRasterized && avatar.pMC.mcChar) {
        thaw(avatar);
      }
      var armorSlot:String = eqp[EquipmentSlot.ARMOR] ? EquipmentSlot.ARMOR : EquipmentSlot.CLASS;
      var armor:* = eqp[armorSlot];
      if (armor) {
        avatar.loadMovieAtES(armorSlot, armor.sFile, armor.sLink);
      }
      var weapon:* = eqp[EquipmentSlot.WEAPON];
      if (weapon) {
        avatar.loadMovieAtES(EquipmentSlot.WEAPON, weapon.sFile, weapon.sLink);
      }
    }

    private static function setText(field:*, value:String):void {
      if (field && field.text != value) {
        field.text = value;
      }
    }
  }
}
