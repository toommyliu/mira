package {
  import flash.display.Loader;
  import flash.display.MovieClip;
  import flash.events.Event;
  import flash.events.KeyboardEvent;
  import flash.events.MouseEvent;
  import flash.system.ApplicationDomain;
  import flash.text.TextField;
  import flash.text.TextFieldType;
  import flash.utils.Dictionary;
  import flash.utils.getQualifiedClassName;
  import it.gotoandplay.smartfoxserver.handlers.ExtHandler;
  import liteAssets.draw.FavStore;

  public class Game extends MovieClip {
    // Only the monster copy menu has all its classes in this client.
    private static const LINKED:Array = [ExtHandler, cProto, MonsterMC, DFrame2MC, FavStore];

    public static var objLogin:Object = {iAge: 20, iUpgDays: 1, iEmailStatus: 3};
    public var params:Object = {};
    public var versionAtAttach:String;
    public var sfc:* = new MovieClip();
    public var world:Object;
    public var mcLogin:Object;
    public var mcConnDetail:MovieClip;
    public var mcGameMenu:Object;
    public var litePreference:Object = {data: {}};
    public var ui:Object = {visible: true, dropStack: new MovieClip()};
    public var ldrMC:MovieClip = new MovieClip();
    public var mcExtSWF:MovieClip = new MovieClip();
    public var userPreference:Object = {data: {}};
    public var server:Object = {sName: "Twilly", bOnline: 1, iCount: 4, iMax: 2000, iChat: 2};
    public var cDropsUI:Object;
    private var history:Array = [];

    public function Game() {
      addEventListener(Event.ADDED_TO_STAGE, function(event:Event):void {
        mcConnDetail = new MovieClip();
        mcConnDetail.txtDetail = {text: "Loading"};
        versionAtAttach = params.vars ? params.vars.sVersion : null;
      });
      sfc.record = record("packet");
      sfc.isConnected = true;
      sfc.myUserName = "Hero";
      sfc.myUserId = 3;
      mcLogin = {warning: {visible: false}, sl: {iList: new MovieClip()}};
      var row:* = new MovieClip();
      row.obj = server;
      row.tName = {ti: {text: server.sName}};
      row.addEventListener(MouseEvent.CLICK, function(event:MouseEvent):void { history.push("click"); });
      mcLogin.sl.iList.addChild(row);

      ldrMC.history = {};
      ldrMC.closeHistory = function(dest:MovieClip):void {
        for (var key:String in ldrMC.history) {
          if (ldrMC.history[key].dest === dest) delete ldrMC.history[key];
        }
      };
      mcExtSWF.addChild(new MovieClip());
      addDrop("Gem");
      addDrop("Ore x3");
      cDropsUI = {
        invTree: [{ItemID: 1, sName: "Gem"}, {ItemID: 2, sName: "Ore"}, {ItemID: 3, sName: "Key"}],
        onBtNo: function(item:Object):void {
          history.push("decline " + item.sName);
          for (var i:int = cDropsUI.invTree.length - 1; i >= 0; --i) {
            if (cDropsUI.invTree[i].ItemID == item.ItemID) {
              cDropsUI.invTree.splice(i, 1);
            }
          }
        }
      };

      var leaf:Object = {
        strFrame: "Enter", intHP: 50, intMP: 20, sta: {$tha: 0, $cmc: 1},
        hudAuras: {Ward: {n: 3, seq: 2, end: 0}, Burn: {n: 1, seq: 1, end: 0}}
      };
      leaf.auras = [{nam: "Ward", val: 2.5, cLeaf: leaf}, {nam: "Haste"}];
      var users:Dictionary = new Dictionary(true);
      users.hero = leaf;
      var me:Object = {
        uid: 3, pnm: "Hero", isMyAvatar: true, dataLeaf: leaf,
        objData: {iBagSlots: 2},
        items: [{ItemID: 1, sName: "Gem"}],
        pMC: {
          x: 12, y: 20,
          walkTo: record("walk"), artLoaded: function():Boolean { return true; }
        }
      };
      var guest:Object = {
        pnm: "Guest", npcType: "player", strFrame: "Enter", pMC: {},
        dataLeaf: {strFrame: "Enter"}, objData: {strUsername: "Guest"}
      };
      var rat:Object = {
        npcType: "monster", pMC: {x: 45, y: 55},
        objData: {MonID: 52, MonMapID: 9, strMonName: "Rat", extra: "obj"},
        dataLeaf: {strFrame: "Enter", MonMapID: 9, intHP: 90, intHPMax: 100, intState: 1, auras: [{nam: "Weak", val: 4}]}
      };
      me.target = rat;

      var ring:Object = {
        ItemID: 14, ShopItemID: 21, sName: "Ring", iQty: 2,
        turnin: [{ItemID: 2, sName: "Ore", iQty: 2}], TokID: 2, TokQty: 1, TokName: "Ore"
      };
      world = {
        WALKSPEED: 13, myAvatar: me, avatars: {3: me, 4: guest}, uoTree: users,
        monTree: {9: rat.dataLeaf}, monsters: [rat], strFrame: "Enter", strMapName: "town",
        auraDescs: {Ward: "Shield"}, auraCatOf: function(aura:Object):String { return aura.cat; },
        arrSolid: [1], arrSolidR: [2], map: new MovieClip(),
        invTree: {2: {sName: "Ore", ItemID: 2, iQty: 1}}, shopinfo: {items: [null, ring]},
        questTree: {42: {QuestID: 42, sName: "Daily", sField: "id0", iIndex: 5}},
        getQuestValue: function(index:int):int { history.push(["quest", index]); return 0; },
        isQuestInProgress: function(id:int):Boolean { return world.questTree[id].status != null; },
        getAchievement: function(field:String, index:int):int { return field == "id0" && index == 5 ? 1 : 0; },
        objInfo: {firstNews: false}, actions: {active: []}, GCD: 0, GCDTS: 0,
        getMonster: function(id:int):Object {
          for each (var monster:Object in world.monsters) {
            if (monster.objData.MonMapID == id) return monster;
          }
          return null;
        },
        getMonstersByCell: function(cell:String):Array {
          return world.monsters.filter(function(monster:Object, index:int, all:Array):Boolean {
            return monster.dataLeaf != null && monster.dataLeaf.strFrame == cell;
          });
        },
        getAvatarByUserName: function(name:String):Object { return name.toLowerCase() == "guest" ? guest : null; },
        moveRequest: function(move:Object):void { history.push(["move", move.tx, move.ty, move.sp]); },
        "goto": record("goto"),
        aggroAllMon: record("provoke"),
        cancelTarget: record("cancel"),
        setTarget: function(target:Object):void { history.push(target.objData.MonMapID || target.npcType); },
        approachTarget: record("approach"),
        testAction: function(skill:Object):void {
          skill.actID = 1;
          history.push(["cast", skill.index]);
        }
      };
      for (var i:int = 0; i < 6; i++) {
        world.actions.active.push({index: i, isOK: true, mp: 2, cd: 100, ts: 0, tgt: "h", ref: "a" + i, range: 15});
      }
    }

    public function stockShop():void {
      var blade:Object = {
        ItemID: 30, ShopItemID: 31, sName: "Blade", sType: "Sword", iLvl: 50,
        iCost: 100, bCoins: 0, iQSindex: -1
      };
      var me:Object = world.myAvatar;
      me.objData = {intLevel: 20, intGold: 5000, iBagSlots: 20};
      me.isItemInInventory = me.isItemInBank = function(id:int):Boolean { return false; };
      world.shopinfo = {ShopID: 5, sField: "", items: [blade]};
      world.curRoom = 1;
      world.coolDown = function(action:String):Boolean { return true; };
      world.maximumShopBuys = function(item:Object):int { return 1; };
      sfc.sendXtMessage = record("xt");
    }

    public function isHouseItem(item:Object):Boolean { return item.sType == "House"; }

    public function startMapLoad():void {
      world.strMapFileName = "town.swf";
      world.ldr_map = new Loader();
      world.mapEntered = false;
      world.mapLoadInProgress = true;
      world.reloadCurrentMap = function():void {
        history.push("reload");
        startMapLoad();
      };
      mcConnDetail.txtDetail.text = "Loading Map Files...";
      if (!mcConnDetail.stage) showDialog(true);
    }

    public function showDialog(shown:Boolean):void {
      if (shown) addChild(mcConnDetail);
      else removeChild(mcConnDetail);
    }

    public function get bankReads():int {
      return LPFFrameBankAQ.reads;
    }

    public var bank:LPFFrameBankAQ;
    public var previousBank:LPFFrameBankAQ;

    public function openBank():void {
      previousBank = bank;
      bank = new LPFFrameBankAQ();
    }

    public function get favoriteListeners():int { return FavStore.listeners.length; }

    public function combatPacket():void {
      sfc.dispatchEvent(new CombatPacket());
    }

    public function clearConsumable():void {
      var skill:Object = {ref: "i1", sArg1: "42"};
      var icon:MovieClip = new MovieClip();
      icon.cnt = icon.addChild(new MovieClip());
      icon.item = {ItemID: 42};
      world.getActionByRef = function(ref:String):Object { return skill; };
      world.getActIcons = function(action:Object):Array { return [icon]; };
      sfc.dispatchEvent(new CombatPacket("seia"));
      skill.sArg1 = "";
      icon.item = null;
      icon.cnt.addChild(new MovieClip());
    }

    public function setupNames():void {
      world.myAvatar.pMC.pname = {ti: new NameField(), tg: new NameField()};
      ui.mcPortrait = {strName: new NameField()};
      ui.mcPortraitTarget = {strName: new NameField()};
      world.myAvatar.target = world.myAvatar;
    }

    public function getFilePath():String { return "https://game.aq.com/game/gamefiles/"; }

    public function getRankFromPoints(points:int):int { return points >= 900 ? 2 : 1; }

    public function setupRedact():void {
      sfc = new MovieClip();
      var me:Object = world.myAvatar;
      var guest:Object = world.avatars[4];
      costume(me, "M", {
        ar: {sFile: "classes/M/hero.swf", sLink: "Hero"},
        Weapon: {sFile: "items/swords/blade.swf", sLink: "Blade"},
        ba: {sFile: "items/capes/cape.swf", sLink: "Cape"},
        he: {sFile: "items/helms/helm.swf", sLink: "Helm"},
        pe: {sFile: "items/pets/pet.swf", sLink: "Pet"},
        mi: {sFile: "items/ground/rune.swf", sLink: "Rune"}
      });
      costume(guest, "F", {
        co: {sFile: "items/armors/robe.swf", sLink: "Robe"},
        Weapon: {sFile: "items/axes/axe.swf", sLink: "Axe"},
        ba: {sFile: "items/capes/cape.swf", sLink: "Cape"},
        he: {sFile: "items/helms/helm.swf", sLink: "Helm"},
        pe: {sFile: "items/pets/pet.swf", sLink: "Pet"},
        mi: {sFile: "items/ground/rune.swf", sLink: "Rune"}
      });
      guest.pMC.isRasterized = true;
      me.target = guest;
      world.getClass = function(name:String):Class {
        if (name == "mcHeadM") return mcHeadM;
        if (name == "mcHeadF") return mcHeadF;
        return null;
      };
      world.copyAvatarMC = function(mc:MovieClip):void {
        history.push(["copyClone"]);
        if (mc && mc.parent && "pAV" in mc.parent) {
          Object(mc.parent).pAV = world.myAvatar;
        }
        if (mc && mc.chest) {
          while (mc.chest.numChildren > 0) mc.chest.removeChildAt(0);
          mc.chest.addChild(new MovieClip());
        }
        if (mc && mc.head) {
          mc.head.addChildAt(new CustomFace(), 0);
          if (mc.head.numChildren > 1) mc.head.removeChildAt(1);
        }
      };
      ui.mcPortrait = makePortrait(me);
      ui.mcPortraitTarget = makePortrait(guest);
      ui.nc = {visible: true};
      ui.mcHistory = {visible: true};
      var area:NameField = new NameField();
      area.text = "battleon-12345";
      var chat:TextField = new TextField();
      chat.type = TextFieldType.INPUT;
      addChild(chat);
      var tt:NameField = new NameField();
      tt.text = "To Friend: ";
      var ncPrefix:NameField = new NameField();
      ncPrefix.text = "To Friend:";
      var ncText:TextField = new TextField();
      ncText.type = TextFieldType.INPUT;
      ui.mcInterface = {
        mcGold: {visible: true}, t1: {visible: true}, te: chat, tt: tt, ncPrefix: ncPrefix, ncText: ncText,
        areaList: {cnt: {visible: true}, title: {t1: area}}
      };
      world.strMapName = "battleon";
      world.map.txtHouse = new NameField();
      world.map.txtHouse.text = "Hero's House";
      var panel:MovieClip = new MovieClip();
      panel.strName = panel.addChild(new TextField());
      panel.strName.text = "Guest";
      ui.mcPartyFrame = new MovieClip();
      ui.mcPartyFrame.addChild(panel);
      me.objData.intGold = 123456;
      me.objData.intCoins = 500;
      var popup:MovieClip = new MovieClip();
      var layout:MovieClip = popup.addChild(new MovieClip()) as MovieClip;
      var pnl:MovieClip = layout.addChild(new MovieClip()) as MovieClip;
      var frame:MovieClip = pnl.addChild(new MovieClip()) as MovieClip;
      var footer:LPFListFooter = frame.addChild(new LPFListFooter()) as LPFListFooter;
      var goldPill:MovieClip = footer.addChild(new MovieClip()) as MovieClip;
      var goldText:TextField = goldPill.addChild(new TextField()) as TextField;
      goldText.text = "1,000g";
      var acPill:MovieClip = footer.addChild(new MovieClip()) as MovieClip;
      var acText:TextField = acPill.addChild(new TextField()) as TextField;
      acText.text = "450";
      var cost:LPFFrameCostDisplay = pnl.addChild(new LPFFrameCostDisplay()) as LPFFrameCostDisplay;
      var costPill:MovieClip = cost.addChild(new MovieClip()) as MovieClip;
      var costText:TextField = costPill.addChild(new TextField()) as TextField;
      costText.text = "500";
      var enh:LPFFrameEnhText = pnl.addChild(new LPFFrameEnhText()) as LPFFrameEnhText;
      var stats:MovieClip = enh.addChild(new MovieClip()) as MovieClip;
      var statRow:MovieClip = stats.addChild(new MovieClip()) as MovieClip;
      var statVal:TextField = statRow.addChild(new TextField()) as TextField;
      statVal.text = "500";
      popup.mergeGoldPill = goldPill;
      popup.mergeAcPill = acPill;
      popup.costPill = costPill;
      popup.statRow = statRow;
      ui.mcPopup = popup;
    }

    private function makePortrait(avatar:Object):Object {
      var head:MovieClip = new MovieClip();
      var face:MovieClip = new CustomFace();
      face.name = "face";
      head.addChildAt(face, 0);
      head.helm = {visible: true};
      head.hair = {visible: false};
      return {
        pAV: avatar,
        strName: new NameField(),
        mcHead: {head: head, backhair: {visible: true}}
      };
    }

    public function setupCloneMonster():void {
      world.objExtra = {bChar: 1};
      var pMC:SealedMonsterMC = new SealedMonsterMC();
      pMC.addChild(new MovieClip());
      var mc:CharMC = new CharMC();
      for each (var slot:String in ["chest", "weapon", "weaponOff", "cape", "backhair", "fronthand", "head"]) {
        mc[slot] = mc.addChild(new MovieClip());
      }
      mc.chest.addChild(new MovieClip());
      mc.weapon.addChild(new MovieClip());
      mc.head.addChildAt(new CustomFace(), 0);
      mc.head.helm = mc.head.addChild(new MovieClip());
      mc.head.hair = mc.head.addChild(new MovieClip());
      pMC.addChildAt(mc, 1);
      pMC.mcChar = mc;
      pMC.pAV = world.monsters[0];
      pMC.pname = {ti: new NameField()};
      pMC.pname.ti.text = "Hero";
      world.monsters[0].objData.strMonName = "Hero";
      world.monsters[0].pMC = pMC;
    }

    public function rasterizeAvatar(uid:int):void {
      var pMC:* = world.avatars[uid].pMC;
      for each (var slot:String in ["chest", "hip", "weapon", "head", "fronthand"]) {
        var clip:MovieClip = pMC.mcChar[slot];
        if (clip.numChildren > 0) clip.getChildAt(0).visible = false;
        var wrap:MovieClip = new MovieClip();
        wrap.name = "rasterWrap";
        clip.addChildAt(wrap, 0);
      }
      pMC.isRasterized = true;
    }

    public function lateArmorLoad(uid:int):void {
      var mc:* = world.avatars[uid].pMC.mcChar;
      for each (var slot:String in ["chest", "hip"]) {
        var clip:MovieClip = mc[slot];
        clip.removeChildAt(0);
        clip.addChild(new MovieClip());
      }
      var face:* = mc.head.getChildByName("face");
      if (face) mc.head.removeChild(face);
      var realFace:MovieClip = new CustomFace();
      realFace.name = "face";
      mc.head.addChildAt(realFace, 0);
      mc.fronthand.removeChildAt(0);
      mc.fronthand.addChildAt(new MovieClip(), 0);
    }

    public function slotAudit(uid:int):Array {
      var mc:* = world.avatars[uid].pMC.mcChar;
      return [
        mc.hip.numChildren,
        getQualifiedClassName(mc.hip.getChildAt(0)),
        mc.head.getChildByName("rasterWrap") != null,
        mc.fronthand.numChildren,
        mc.fronthand.numChildren > 1 && mc.fronthand.getChildAt(1) === mc.gauntlet
      ];
    }

    public function cloneHeadInfo():Array {
      var head:MovieClip = world.monsters[0].pMC.mcChar.head;
      return [getQualifiedClassName(head.getChildAt(0)), head.numChildren];
    }

    public function portraitFace(which:String):String {
      var portrait:Object = ui[which];
      var face:* = portrait && portrait.mcHead && portrait.mcHead.head
        ? portrait.mcHead.head.getChildByName("face")
        : null;
      return face ? getQualifiedClassName(face) : "";
    }

    public function cloneWearing(slot:String):String {
      var mc:* = world.monsters[0].pMC.mcChar;
      return getQualifiedClassName(mc[slot].getChildAt(0));
    }

    private function costume(avatar:Object, gender:String, eqp:Object):void {
      var pMC:MovieClip = new MovieClip();
      var mc:CharMC = new CharMC();
      for each (var slot:String in ["chest", "hip", "weapon", "weaponOff", "cape", "backhair", "fronthand", "head"]) {
        mc[slot] = mc.addChild(new MovieClip());
      }
      mc.chest.addChild(new MovieClip());
      mc.hip.addChild(new MovieClip());
      mc.weapon.addChild(new MovieClip());
      mc.weaponOff.addChild(new MovieClip());
      mc.fronthand.addChild(new MovieClip());
      mc.gauntlet = mc.fronthand.addChild(new MovieClip());
      var face:MovieClip = new CustomFace();
      face.name = "face";
      mc.head.addChildAt(face, 0);
      mc.head.helm = mc.head.addChild(new MovieClip());
      mc.head.hair = mc.head.addChild(new MovieClip());
      mc.head.hair.visible = false;
      mc.backhair.visible = false;
      mc.onMove = false;
      pMC.mcChar = mc;
      pMC.strGender = gender;
      pMC.bBackHair = true;
      pMC.helmBackHair = false;
      pMC.isRasterized = false;
      pMC.pname = {ti: new NameField(), tg: new NameField()};
      pMC.pname.ti.text = avatar.pnm;
      pMC.pname.tg.text = "< Guild >";
      pMC.bubble = {visible: true};
      pMC.cShadow = {visible: true};
      pMC.shadow = {alpha: 0};
      pMC.derasterizeChar = function():void {
        pMC.isRasterized = false;
        for each (var slot:String in ["chest", "hip", "weapon", "head", "fronthand"]) {
          var clip:MovieClip = mc[slot];
          if (clip.numChildren > 0 && clip.getChildAt(0).name == "rasterWrap") {
            clip.removeChildAt(0);
            if (clip.numChildren > 0) clip.getChildAt(0).visible = true;
          }
        }
        history.push(["derasterize", avatar.pnm]);
      };
      pMC.loadArmorPiecesFromDomain = function(link:String, domain:ApplicationDomain):void {
        history.push(["dress", avatar.pnm, link]);
        var piece:Class = domain.getDefinition(link + gender + "Chest") as Class;
        mc.chest.removeChildAt(0);
        mc.chest.addChild(new piece());
        if (domain.hasDefinition(link + gender + "Hip")) {
          var hipPiece:Class = domain.getDefinition(link + gender + "Hip") as Class;
          mc.hip.removeChildAt(0);
          mc.hip.addChild(new hipPiece());
        }
        if (domain.hasDefinition(link + gender + "Hand")) {
          var handPiece:Class = domain.getDefinition(link + gender + "Hand") as Class;
          mc.fronthand.removeChildAt(0);
          mc.fronthand.addChildAt(new handPiece(), 0);
        }
      };
      pMC.updateName = function():void {
        history.push(["name", avatar.pnm]);
        pMC.pname.ti.text = avatar.pnm;
      };
      pMC.setHelmVisibility = function(show:Boolean):void {
        mc.head.helm.visible = show;
        mc.head.hair.visible = !show;
        mc.backhair.visible = !show && pMC.bBackHair;
      };
      avatar.pMC = pMC;
      avatar.petMC = {visible: true};
      avatar.objData = {strUsername: avatar.pnm, strGender: gender, eqp: eqp};
      avatar.dataLeaf = {strFrame: "Enter", intState: 1};
      avatar.loadMovieAtES = function(slot:String, file:String, link:String):void {
        history.push(["equip", avatar.pnm, slot, file, link]);
      };
    }

    public function wearing(uid:int, slot:String):String {
      return getQualifiedClassName(world.avatars[uid].pMC.mcChar[slot].getChildAt(0));
    }

    public function equip(uid:int):void {
      var chest:MovieClip = world.avatars[uid].pMC.mcChar.chest;
      chest.removeChildAt(0);
      chest.addChild(new MovieClip());
    }

    public function partyLabels():Array {
      var panel:MovieClip = ui.mcPartyFrame.getChildAt(0);
      var labels:Array = [];
      for (var i:int = 0; i < panel.numChildren; i++) {
        var label:TextField = panel.getChildAt(i) as TextField;
        labels.push([label.text, label.visible, label.mouseEnabled]);
      }
      return labels;
    }

    public function chatKey(code:uint):void {
      ui.mcInterface.te.dispatchEvent(new KeyboardEvent(KeyboardEvent.KEY_DOWN, true, false, 0, code));
    }

    public function setupLogin():void {
      world.myAvatar = null;
      var form:MovieClip = new MovieClip();
      var nested:MovieClip = form.addChild(new MovieClip()) as MovieClip;
      var user:TextField = nested.addChild(new TextField()) as TextField;
      user.type = TextFieldType.INPUT;
      user.name = "user";
      var label:TextField = nested.addChild(new TextField()) as TextField;
      label.name = "label";
      form.sl = form.addChild(new MovieClip());
      form.sl.txtServerSelect = form.sl.addChild(new TextField());
      mcLogin = form;
      addChild(form);
    }

    public function loginMasks():Array {
      var nested:MovieClip = mcLogin.getChildAt(0);
      return [
        TextField(nested.getChildByName("user")).displayAsPassword,
        TextField(nested.getChildByName("label")).displayAsPassword
      ];
    }

    public function showPortrait(avatar:Object):void {
      history.push(["portrait", avatar.pnm]);
      if (ui.mcPortrait && ui.mcPortrait.mcHead) {
        ui.mcPortrait.mcHead.head.helm.visible = true;
        ui.mcPortrait.mcHead.head.hair.visible = false;
        restorePortraitFace(ui.mcPortrait.mcHead.head);
      }
    }
    public function showPortraitTarget(avatar:Object):void {
      history.push(["target", avatar.pnm]);
      if (ui.mcPortraitTarget && ui.mcPortraitTarget.mcHead) {
        var isMon:Boolean = avatar.npcType == "monster";
        ui.mcPortraitTarget.mcHead.head.helm.visible = !isMon;
        ui.mcPortraitTarget.mcHead.head.hair.visible = false;
        restorePortraitFace(ui.mcPortraitTarget.mcHead.head);
      }
    }
    private function restorePortraitFace(head:*):void {
      if (!(head is MovieClip)) return;
      var old:* = head.getChildByName("face");
      if (old) head.removeChild(old);
      var face:MovieClip = new CustomFace();
      face.name = "face";
      head.addChildAt(face, 0);
    }
    public function updateAreaName():void {
      if (ui.mcInterface && ui.mcInterface.areaList && ui.mcInterface.areaList.title) {
        ui.mcInterface.areaList.title.t1.text = "battleon-12345";
      }
    }

    public var hudReads:int = 0;

    public function get pAurasUI():Object {
      hudReads++;
      return null;
    }

    public function setupExtras():void {
      world = new MovieClip();
      world.monster = addChild(new MonsterMC());
      world.map = new MovieClip();
      world.CHARS = world.addChild(new MovieClip());
      sfc = new MovieClip();
    }

    public function addCombatClips():void {
      var actor:MovieClip = new MovieClip();
      world.CHARS.addChild(actor);
      world.hit = actor.addChild(new hitDisplay());
      world.aura = actor.addChild(new auraDisplay());
      world.other = actor.addChild(new MovieClip());
    }

    public function account(value:Object):void { objLogin = value; }

    public function lockPotion():void {
      world.lockdownPots = true;
      world.lockdownPotsTS = new Date().time;
    }

    public function startSelfAttack():void {
      world.myAvatar.target = world.myAvatar;
      world.autoAttack = true;
      world.cancelTarget = function():void {
        if (world.autoAttack) {
          world.autoAttack = false;
          return;
        }
        world.myAvatar.target = null;
      };
    }

    public function startCooldown(elapsed:int = 0):void {
      var skill:Object = world.actions.active[1];
      skill.cd = 30000;
      skill.ts = new Date().time - elapsed;
      delete world.myAvatar.dataLeaf.sta.$tha;
      delete world.actions.active[2].ts;
    }

    public function clearGlobalTimestamp():void { delete world.GCDTS; }

    public function enterMap():void {
      world.map = {stage: stage, isPlaying: false, numChildren: 0};
      world.bitWalk = true;
      world.moveToCell = function(cell:String, pad:String, clientOnly:Boolean = false):void {
        history.push(["jump", cell, pad, clientOnly]);
        world.map.currentLabel = world.strFrame = cell;
        world.strPad = pad;
        var destination:Object = world.map[pad];
        world.myAvatar.pMC.x = destination ? destination.x : 480;
        world.myAvatar.pMC.y = destination ? destination.y : 275;
      };
    }

    public function startForegroundLoad():void {
      addChild(ldrMC);
      ldrMC.history.front = {dest: "foreground"};
    }

    public function startCutscene(cell:String):void {
      enterMap();
      var pending:Boolean = true;
      var base:int = mcExtSWF.numChildren;
      world.cHandle = {isPending: function():Boolean { return pending; }};
      addChild(ldrMC);
      ldrMC.history.movie = {dest: mcExtSWF};
      ui.visible = world.visible = false;
      var poll:Function = function(event:Event):void {
        if (mcExtSWF.numChildren > base) {
          removeEventListener(Event.ENTER_FRAME, poll);
          pending = false;
          world.moveToCell(cell, "Left");
        }
      };
      addEventListener(Event.ENTER_FRAME, poll);
    }

    public function finishMovie():void {
      mcExtSWF.addChild(new MovieClip());
      delete ldrMC.history.movie;
      removeChild(ldrMC);
    }

    public function addDrop(name:String):void {
      var frame:DFrame2MC = new DFrame2MC();
      frame.cnt = {strName: {text: name}, nbtn: new MovieClip(), ybtn: new MovieClip()};
      frame.cnt.nbtn.addEventListener(MouseEvent.CLICK, function(event:MouseEvent):void {
        history.push("click " + name);
        ui.dropStack.removeChild(frame);
      });
      ui.dropStack.addChild(frame);
    }

    private function record(name:String):Function {
      return function(...args):void { history.push([name].concat(args)); };
    }

    public function drain():Array { return history.splice(0); }
    public function clearExternamSWF():void {
      history.push("clear");
      mcExtSWF.removeChildren();
      world.visible = true;
      ui.visible = true;
    }
  }
}

class NameField {
  public var writes:int = 0;
  private var value:String = "";
  public function get text():String { return value; }
  public function set text(name:String):void {
    writes++;
    value = name;
  }
}

dynamic class CharMC extends flash.display.MovieClip {
  public var frames:Array = [];
  override public function gotoAndPlay(frame:Object, scene:String = null):void { frames.push(frame); }
  override public function gotoAndStop(frame:Object, scene:String = null):void { frames.push(frame); }
}

class CombatPacket extends flash.events.Event {
  public var params:Object = {type: "json", dataObj: {cmd: "ct"}};

  public function CombatPacket(command:String = "ct") {
    super("onExtensionResponse");
    params.dataObj.cmd = command;
  }
}

class LPFListFooter extends flash.display.Sprite {}
class LPFFrameCostDisplay extends flash.display.MovieClip {}
class LPFFrameEnhText extends flash.display.MovieClip {}
class mcHeadM extends flash.display.MovieClip {}
class mcHeadF extends flash.display.MovieClip {}
class CustomFace extends flash.display.MovieClip {}
class SealedMonsterMC extends flash.display.MovieClip {
  public var mcChar:CharMC;
  public var pname:Object;
  public var pAV:Object;
}
