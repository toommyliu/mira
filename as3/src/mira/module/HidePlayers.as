package mira.module {
	public class HidePlayers extends Module {
		public function HidePlayers() {
			super("HidePlayers");
		}

		override public function onToggle(game:*):void {
			reconcilePlayers(game);
		}

		override public function onFrame(game:*):void {
			reconcilePlayers(game);
		}

		private function reconcilePlayers(game:*):void {
			// The game's Hide Players option can change while Mira is hiding everyone.
			var data:Object = enabled ? null : game.litePreference.data;
			var visible:Boolean = !enabled && !data.bHidePlayers;
			var options:Object = data && data.bHidePlayers ? data.dOptions : null;
			for (var id:* in game.world.avatars) {
				var player:* = game.world.avatars[id];
				reconcilePlayer(player, visible, options);
			}
		}

		private function reconcilePlayer(player:*, visible:Boolean, options:Object):void {
			if (!player || player.isMyAvatar || !player.pMC) {
				return;
			}

			setVisible(player.pMC.mcChar, visible);
			setVisible(player.pMC.pname, visible || (options && options.showNames));
			setVisible(player.pMC.shadow, visible || (options && options.showShadows));
			setVisible(player.petMC, !enabled && player.pMC.visible);
			setVisible(player.pMC.cShadow, visible);
			setAlpha(player.pMC.shadow, enabled ? 0 : 1);
		}

		private function setVisible(target:*, visible:Boolean):void {
			if (target && target.visible != visible) {
				target.visible = visible;
			}
		}

		private function setAlpha(target:*, alpha:Number):void {
			if (target && target.alpha != alpha) {
				target.alpha = alpha;
			}
		}
	}
}
