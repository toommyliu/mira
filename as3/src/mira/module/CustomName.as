package mira.module {
  import mira.Main;

  public class CustomName extends FrameEffect {
    public static const instance:CustomName = new CustomName();

    private var customName:String;
    private var portraitName:String;
    private var customGuild:String;

    public function setName(name:String):void {
      customName = name;
      portraitName = name.toUpperCase();
      refresh();
    }

    public function setGuild(name:String):void {
      customGuild = name == "" ? "" : "< " + name + " >";
      refresh();
    }

    public function resetName():void {
      customName = null;
      var game:* = Main.Game;
      var avatar:* = shownAvatar(game);
      if (avatar != null) {
        avatar.pMC.updateName();
        game.world.updatePortrait(avatar);
      }
      refresh();
    }

    public function resetGuild():void {
      customGuild = null;
      var avatar:* = shownAvatar(Main.Game);
      if (avatar != null) {
        setText(avatar.pMC.pname.tg, avatar.objData.guild == null
          ? ""
          : "< " + String(avatar.objData.guild.Name) + " >");
      }
      refresh();
    }

    private function refresh():void {
      var active:Boolean = customName != null || customGuild != null;
      if (active != enabled) {
        enabled = active;
      } else if (running) {
        onFrame(Main.Game);
      }
    }

    override protected function onToggle(game:*):void {
      if (running) {
        game.sfc.addEventListener("onExtensionResponse", onPacket, false, -1);
        onFrame(game);
      } else {
        game.sfc.removeEventListener("onExtensionResponse", onPacket);
      }
    }

    private function onPacket(event:*):void {
      onFrame(Main.Game);
    }

    override protected function onFrame(game:*):void {
      var avatar:* = shownAvatar(game);
      if (avatar == null) {
        return;
      }
      if (customName != null) {
        setText(avatar.pMC.pname.ti, customName);
        if (game.ui.mcPortrait) {
          setText(game.ui.mcPortrait.strName, portraitName);
        }
        if (avatar.target == avatar && game.ui.mcPortraitTarget) {
          setText(game.ui.mcPortraitTarget.strName, portraitName);
        }
      }
      if (customGuild != null) {
        setText(avatar.pMC.pname.tg, customGuild);
      }
    }

    private static function setText(field:*, value:String):void {
      if (field && field.text != value) {
        field.text = value;
      }
    }

    private static function shownAvatar(game:*):* {
      var avatar:* = game && game.world ? game.world.myAvatar : null;
      if (avatar == null || avatar.objData == null || !avatar.pMC || !avatar.pMC.pname || !game.ui) {
        return null;
      }
      return avatar;
    }
  }

}
