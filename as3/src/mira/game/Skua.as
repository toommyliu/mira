package mira.game {
  import flash.events.MouseEvent;
  import flash.utils.Dictionary;
  import flash.utils.clearInterval;
  import flash.utils.setInterval;
  import mira.Main;

  [BridgeNamespace("skua")]
  public class Skua {
    private static const SERVER_NOTICE:Object = {
      "offline": "Server currently offline!",
      "full": "Server is Full!",
      "chat-restricted": "Account Restricted to Moglin Sage Server Only.",
      "underage-chat": "Ask your parent to upgrade your account in order to play on chat enabled servers.",
      "member-only": "Member Server! Do you want to upgrade your account to access this premium server now?",
      "test-client-required": "Testing Server! Do you want to switch to the testing game client?",
      "email-unconfirmed": "This server requires a confirmed email address."
    };

    private static var pendingServer:uint;

    private static function cancelConnect():void {
      clearInterval(pendingServer);
      pendingServer = 0;
    }

    [BridgeExport]
    public static function connectToServer(server:String):String {
      var selected:Object = JSON.parse(server);
      var game:Object = Main.Game;
      var attempts:int = 25;
      cancelConnect();
      pendingServer = setInterval(function():void {
        if (!game || Main.Game !== game) {
          cancelConnect();
          return;
        }
        var login:Object = Auth.getLoginInfo(game);
        if (login && game.mcLogin) {
          cancelConnect();
          connect(game, selected, login);
        } else if (--attempts == 0) {
          cancelConnect();
        }
      }, 1000);
      return "true";
    }

    private static function connect(game:Object, selected:Object, login:Object):void {
      game.showTracking("4");
      if (game.serialCmdMode) {
        return;
      }
      var refusal:Object = Auth.serverSelectionFailure(selected, login, selected.sName);
      if (refusal) {
        game.MsgBox.notify(SERVER_NOTICE[refusal.reason]);
        return;
      }
      game.objServerInfo = selected;
      game.chatF.iChat = selected.iChat;
      var modals:Object = game.mcLogin.ModalStack;
      for (var i:int = modals ? modals.numChildren - 1 : -1; i >= 0; --i) {
        var modal:Object = modals.getChildAt(i);
        if ("fClose" in modal && modal.fClose is Function) {
          modal.fClose();
        }
      }
      game.connectTo(selected.sIP, selected.iPort);
    }

    [BridgeExport]
    public static function clickServer(serverName:String):String {
      var list:Object = Main.Game.mcLogin.sl.iList;
      var name:String = serverName.toLowerCase();
      for (var i:int = 0; i < list.numChildren; ++i) {
        var row:Object = list.getChildAt(i);
        if (row.tName && row.tName.ti.text.toLowerCase().indexOf(name) >= 0) {
          cancelConnect();
          row.dispatchEvent(new MouseEvent(MouseEvent.CLICK));
          return "true";
        }
      }
      return "false";
    }

    [BridgeExport]
    public static function isLoggedIn():String {
      return String(Auth.isLoggedIn());
    }

    [BridgeExport]
    public static function isKicked():String {
      var login:Object = Main.Game.mcLogin;
      return String(login != null && login.warning.visible);
    }

    [BridgeExport]
    public static function walkTo(xPos:int, yPos:int, walkSpeed:int):void {
      Player.walk(xPos, yPos, walkSpeed == 8 ? Main.Game.world.WALKSPEED : walkSpeed);
    }

    [BridgeExport]
    public static function untargetSelf():void {
      var world:Object = Main.Game.world;
      if (world.myAvatar.target === world.myAvatar) {
        world.cancelTarget();
      }
    }

    [BridgeExport]
    public static function attackPlayer(name:String):String {
      return approach(Main.Game.world.getAvatarByUserName(name));
    }

    [BridgeExport]
    public static function getAvatar(id:int):String {
      return JSON.stringify(Main.Game.world.avatars[id].objData);
    }

    [BridgeExport]
    public static function getLoadouts():String {
      return JSON.stringify(Main.Game.world.objInfo.customs.loadouts);
    }

    [BridgeExport]
    public static function gender():String {
      return JSON.stringify(Player.getGender());
    }

    [BridgeExport]
    public static function rejectExcept(whitelist:String):String {
      var keep:Array = whitelist.split(",");
      if (Main.Game.litePreference.data.bCustomDrops) {
        var drops:Object = Main.Game.cDropsUI;
        if (!drops || !(drops.invTree is Array)) {
          return "false";
        }
        // onBtNo reads every ItemID and splices invTree synchronously.
        var items:Array = drops.invTree;
        var reject:Array = [];
        for (var index:int = 0; index < items.length; ++index) {
          var item:Object = items[index];
          if (!item || item.ItemID == null || !(item.sName is String)) {
            return "false";
          }
          if (keep.indexOf(item.sName.toLowerCase()) < 0) {
            reject.push(item);
          }
        }
        for each (var drop:Object in reject) {
          drops.onBtNo(drop);
        }
      } else {
        var stack:Object = Main.Game.ui.dropStack;
        // Clicking No can remove the frame immediately.
        for (var i:int = stack.numChildren - 1; i >= 0; --i) {
          var frame:Object = stack.getChildAt(i);
          if (!DropList.isDropFrame(frame)) {
            continue;
          }
          var shown:Array = DropList.nameAndCount(frame.cnt.strName.text.toLowerCase());
          if (shown && keep.indexOf(shown[1]) < 0) {
            frame.cnt.nbtn.dispatchEvent(new MouseEvent(MouseEvent.CLICK));
          }
        }
      }
      return "true";
    }

    [BridgeExport]
    public static function jumpCorrectRoom(cell:String, pad:String, autoCorrect:Boolean = true, clientOnly:Boolean = false):void {
      Player.moveToCell(cell, pad, autoCorrect, clientOnly);
    }

    [BridgeExport]
    public static function disableDeathAd(enable:Boolean):void {
      Main.Game.userPreference.data.bDeathAd = !enable;
    }

    [BridgeExport]
    public static function skipCutscenes():void {
      Settings.skipCutscenes();
    }

    [BridgeExport]
    public static function hidePlayers(enabled:Boolean):void {
      var world:Object = Main.Game.world;
      for each (var avatar:Object in world.avatars) {
        if (!avatar || !avatar.pnm || avatar.isMyAvatar) {
          continue;
        }
        if (enabled) {
          avatar.hideMC();
        } else if (avatar.strFrame == world.strFrame) {
          avatar.showMC();
        }
      }
    }

    private static const effects:Dictionary = new Dictionary(true);

    [BridgeExport]
    public static function disableFX(enabled:Boolean):void {
      for each (var avatar:Object in Main.Game.world.avatars) {
        var root:Object = avatar.rootClass;
        if (enabled) {
          if (avatar.pMC.spFX) {
            effects[avatar] = root.spFX;
          }
          root.spFX = null;
        } else {
          root.spFX = effects[avatar];
        }
      }
    }

    [BridgeExport]
    public static function killLag(enable:Boolean):void {
      Settings.setWorldVisible(!enable);
    }

    private static function monsterData(avatar:Object):Object {
      var data:Object = {};
      for (var field:String in avatar.objData) {
        data[field] = avatar.objData[field];
      }
      var leaf:Object = avatar.dataLeaf;
      if (leaf) {
        data.intHP = leaf.intHP;
        data.intHPMax = leaf.intHPMax;
        data.intState = leaf.intState;
      }
      return data;
    }

    internal static function hasMonsterData(monster:Object):Boolean {
      return monster && monster.objData && monster.objData.strMonName is String;
    }

    private static function inCell(monster:Object, cell:String):Boolean {
      return hasMonsterData(monster) && monster.pMC && monster.dataLeaf && monster.dataLeaf.strFrame == cell;
    }

    [BridgeExport]
    public static function availableMonsters():String {
      var world:Object = Main.Game.world;
      var cell:String = world.strFrame;
      var rows:Array = [];
      for each (var monster:Object in world.monsters) {
        if (inCell(monster, cell)) {
          rows.push(monsterData(monster));
        }
      }
      return JSON.stringify(rows);
    }

    [BridgeExport]
    public static function getMonsters():String {
      var rows:Array = [];
      for each (var monster:Object in Main.Game.world.monsters) {
        if (hasMonsterData(monster)) {
          rows.push(monsterData(monster));
        }
      }
      return JSON.stringify(rows);
    }

    private static function currentTarget():Object {
      var world:Object = Main.Game.world;
      var target:Object = world.myAvatar.target;
      if (!target || (target.dataLeaf && target.dataLeaf.intHP <= 0)) {
        world.cancelTarget();
        return null;
      }
      return target;
    }

    [BridgeExport]
    public static function getTargetMonster():String {
      var target:Object = currentTarget();
      return target ? JSON.stringify(monsterData(target)) : "{}";
    }

    [BridgeExport]
    public static function hasTarget():Boolean {
      var target:Object = currentTarget();
      return target && target.dataLeaf && target.dataLeaf.intHP > 0 && target.dataLeaf.intState > 0;
    }

    [BridgeExport]
    public static function isPlayerLoaded():Boolean {
      try {
        var world:Object = Main.Game.world;
        return world.myAvatar.items.length > 0 && !world.mapLoadInProgress && Boolean(world.myAvatar.pMC.artLoaded());
      } catch (e:Error) {
        return false;
      }
      return false;
    }

    private static function approach(avatar:Object):String {
      if (!avatar || !avatar.pMC) {
        return "false";
      }
      var world:Object = Main.Game.world;
      world.setTarget(avatar);
      world.approachTarget();
      return "true";
    }

    [BridgeExport]
    public static function attackMonsterName(name:String):String {
      return attackMonster(name.toLowerCase(), 0);
    }

    [BridgeExport]
    public static function attackMonsterID(id:int):String {
      return attackMonster(null, id);
    }

    private static function attackMonster(search:String, id:int):String {
      var best:Object;
      var bestAlive:Boolean;
      var bestHP:int;
      var bestMapID:int;
      var world:Object = Main.Game.world;
      var cell:String = world.strFrame;
      for each (var monster:Object in world.monsters) {
        if (!inCell(monster, cell)) {
          continue;
        }
        var data:Object = monster.objData;
        var matches:Boolean = search == null
          ? data.MonMapID == id || data.MonID == id
          : search == "*" || data.strMonName.toLowerCase().indexOf(search) >= 0;
        if (!matches) {
          continue;
        }

        var leaf:Object = monster.dataLeaf;
        var hp:int = leaf.intHP;
        var alive:Boolean = hp > 0 && leaf.intState > 0;
        var mapID:int = data.MonMapID;
        if (!best || (alive != bestAlive ? alive : hp < bestHP || (hp == bestHP && mapID < bestMapID))) {
          best = monster;
          bestAlive = alive;
          bestHP = hp;
          bestMapID = mapID;
        }
      }
      return approach(best);
    }

    private static function action(index:int):Object {
      var actions:Object = Main.Game.world.actions;
      return actions && actions.active ? actions.active[index] : null;
    }

    [BridgeExport]
    public static function canUseSkill(index:int, ignoreTarget:Boolean = false):String {
      var skill:Object = action(index);
      var me:Object = Main.Game.world.myAvatar;
      if (!skill || !me || !me.dataLeaf || !me.dataLeaf.sta || !skill.isOK || skill.lock || skill.skillLock ||
          Combat.potionUnavailable(Main.Game.world, skill) || Combat.cooldown(skill) > 0) {
        return "false";
      }
      var leaf:Object = me.dataLeaf;
      if ((skill.mp && Math.round(skill.mp * leaf.sta.$cmc) > leaf.intMP) || Combat.isDisabled(Main.Game.world, leaf)) {
        return "false";
      }
      return String(ignoreTarget || skill.tgt == "s" || skill.tgt == "f" ||
        Boolean(me.target && me.target.dataLeaf && me.target.dataLeaf.intHP > 0));
    }

    [BridgeExport]
    public static function skillCooldownRemaining(index:int):String {
      var skill:Object = action(index);
      return skill ? String(Combat.cooldown(skill)) : "0";
    }

    [BridgeExport]
    public static function globalCooldownRemaining():String {
      return String(Combat.globalCooldown(Main.Game.world, new Date().time));
    }

    [BridgeExport]
    public static function useSkill(index:int):String {
      var world:Object = Main.Game.world;
      var skill:Object = world.actions.active[index];
      if (!skill || !World.hasCellUserData(world) || Combat.cooldown(skill) > 0) {
        return "false";
      }
      world.testAction(skill);
      return "true";
    }

    [BridgeExport]
    public static function infiniteRange():void {
      Settings.setInfiniteRange(true);
    }

    [BridgeExport]
    public static function magnetize():void {
      Settings.magnetize(false);
    }
  }
}
