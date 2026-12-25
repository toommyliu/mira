package {
  import flash.display.MovieClip;
  import flash.events.Event;
  import flash.events.MouseEvent;
  import flash.utils.Dictionary;
  import it.gotoandplay.smartfoxserver.handlers.ExtHandler;
  import liteAssets.draw.dEntry;
  import liteAssets.draw.FavStore;

  public class Game extends MovieClip {
    // The loader resolves these classes by name through the game domain.
    private static const LINKED:Array = [
      ExtHandler, QFrameMC, LPFElementInvAQRow, LPFElementListItemItem, dEntry, DFrame2MC,
      MonsterMC, LPFPanelBg, LPFPanelBg2, LPFPanelShopAQ, LPFPanelMergeShop,
      LPFPanelListShopInvA, FavStore
    ];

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
        getMonstersByCell: function(cell:String):Array {
          return world.monsters.filter(function(monster:Object, index:int, all:Array):Boolean {
            return monster.dataLeaf != null && monster.dataLeaf.strFrame == cell;
          });
        },
        getAvatarByUserName: function(name:String):Object { return name.toLowerCase() == "guest" ? guest : null; },
        moveRequest: function(move:Object):void { history.push(["move", move.tx, move.ty, move.sp]); },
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

    public function setupNames():void {
      world.myAvatar.pMC.pname = {ti: new NameField(), tg: new NameField()};
      ui.mcPortrait = {strName: new NameField()};
      ui.mcPortraitTarget = {strName: new NameField()};
      world.myAvatar.target = world.myAvatar;
    }

    public var hudReads:int = 0;

    public function get pAurasUI():Object {
      hudReads++;
      return null;
    }

    public function setupExtras():void {
      world = new MovieClip();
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

class CombatPacket extends flash.events.Event {
  public var params:Object = {type: "json", dataObj: {cmd: "ct"}};

  public function CombatPacket() { super("onExtensionResponse"); }
}
